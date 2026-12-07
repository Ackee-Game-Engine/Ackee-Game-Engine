// Ackee C++ SDK — gameplay maths (Phase 37c).
//
// The same set the Rust SDK has (`ackee::mathf`) and the graph's math nodes compute, with the
// same formulas, so gameplay in any of them gets the same bits. Most functions are made only of
// additions, subtractions, multiplications, divisions, square roots and `floor`, which IEEE 754
// rounds the same way in every language; `fingerprint()` hashes them and the Rust SDK and the
// engine pin the same value. That includes `exp`, written from those operations so that
// `interp_to` and the rest of the frame-rate-independent interpolation agree across languages.
//
// `log`, `log2`, `angle`, `rotate_around`, `quat_from_euler` and `quat_to_euler` need the
// platform's logarithm, inverse cosine, sine or arctangent, so across languages they agree to
// within a few units in the last place rather than bit for bit, and the fingerprint leaves them
// out. The operations are written one at a time, in the Rust SDK's order, and clang and GCC are
// told not to fuse a multiply and an add (as in ease.hpp).
//
//     const float x = ackee::mathf::wrap(angle, 0.0f, 360.0f);
//     ackee::mathf::Stream loot{42};
//     const int roll = loot.int_in_range(1, 6);
#pragma once

#include "config.hpp"
#include "math.hpp"

#include <algorithm>
#include <bit>
#include <cmath>
#include <cstdint>
#include <initializer_list>
#include <limits>

#if defined(__clang__)
#define ACKEE_MATHF_NO_CONTRACT _Pragma("clang fp contract(off)")
#else
#define ACKEE_MATHF_NO_CONTRACT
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
namespace mathf {

/// -1, 0 or 1 (0 for NaN as well as for zeros).
[[nodiscard]] inline float sign(float x) noexcept {
    if (x > 0.0f) {
        return 1.0f;
    }
    if (x < 0.0f) {
        return -1.0f;
    }
    return 0.0f;
}

/// -1, 0 or 1.
[[nodiscard]] constexpr std::int32_t sign_i32(std::int32_t x) noexcept { return (x > 0) - (x < 0); }

/// The part after the point, toward negative infinity: `frac(-0.25f)` is 0.75.
[[nodiscard]] inline float frac(float x) noexcept {
    ACKEE_MATHF_NO_CONTRACT
    return x - std::floor(x);
}

/// `x` wrapped into [min, max); `min` when the range is empty or reversed.
[[nodiscard]] inline float wrap(float x, float min, float max) noexcept {
    ACKEE_MATHF_NO_CONTRACT
    const float range = max - min;
    if (!(range > 0.0f)) {
        return min;
    }
    const float offset = x - min;
    const float turns = std::floor(offset / range);
    const float back = turns * range;
    const float inside = offset - back;
    return inside >= range ? min : min + inside;
}

[[nodiscard]] inline float clamp01(float t) noexcept {
    if (t > 0.0f) {
        return t < 1.0f ? t : 1.0f;
    }
    return 0.0f;
}

/// Where `value` sits between `in_a` and `in_b`, carried to the same place between `out_a` and
/// `out_b`. An empty input range gives `out_a`.
[[nodiscard]] inline float map_range(float value, float in_a, float in_b, float out_a, float out_b) noexcept {
    ACKEE_MATHF_NO_CONTRACT
    const float span = in_b - in_a;
    if (span == 0.0f) {
        return out_a;
    }
    const float t = (value - in_a) / span;
    const float out_span = out_b - out_a;
    const float scaled = out_span * t;
    return out_a + scaled;
}

/// `map_range` with the position held between the two ends.
[[nodiscard]] inline float map_range_clamped(float value, float in_a, float in_b, float out_a,
                                             float out_b) noexcept {
    ACKEE_MATHF_NO_CONTRACT
    const float span = in_b - in_a;
    if (span == 0.0f) {
        return out_a;
    }
    const float t = clamp01((value - in_a) / span);
    const float out_span = out_b - out_a;
    const float scaled = out_span * t;
    return out_a + scaled;
}

/// Whether `value` lies between `min` and `max`, each end included or not.
[[nodiscard]] constexpr bool in_range(float value, float min, float max, bool inclusive_min,
                                      bool inclusive_max) noexcept {
    const bool above = inclusive_min ? value >= min : value > min;
    const bool below = inclusive_max ? value <= max : value < max;
    return above && below;
}

/// Whether `a` and `b` are within `tolerance` of each other.
[[nodiscard]] inline bool nearly_equal(float a, float b, float tolerance) noexcept {
    return std::fabs(a - b) <= tolerance;
}

/// 0 when `x` is below `edge`, 1 otherwise.
[[nodiscard]] constexpr float step(float edge, float x) noexcept { return x < edge ? 0.0f : 1.0f; }

/// 0 below `edge0`, 1 above `edge1`, and the smoothstep curve between.
[[nodiscard]] inline float smooth_step(float edge0, float edge1, float x) noexcept {
    ACKEE_MATHF_NO_CONTRACT
    const float span = edge1 - edge0;
    if (span == 0.0f) {
        return step(edge0, x);
    }
    const float t = clamp01((x - edge0) / span);
    const float twice = 2.0f * t;
    const float rest = 3.0f - twice;
    const float square = t * t;
    return square * rest;
}

/// The logarithm of `x` to `base` (the platform's, so not fingerprinted).
[[nodiscard]] inline float log(float x, float base) noexcept { return std::log(x) / std::log(base); }

/// The base-2 logarithm (the platform's, so not fingerprinted).
[[nodiscard]] inline float log2(float x) noexcept { return std::log2(x); }

namespace detail {
inline constexpr float log2_e = 1.44269504088896340736f;
inline constexpr float ln2_hi = 0.69314575f;
inline constexpr float ln2_lo = 1.4286068e-6f;

[[nodiscard]] inline float scale_by_power_of_two(float value, std::int32_t k) noexcept {
    while (k > 127) {
        value *= std::bit_cast<float>(std::uint32_t{254u << 23});
        k -= 127;
    }
    while (k < -126) {
        value *= std::bit_cast<float>(std::uint32_t{1u << 23});
        k += 126;
    }
    return value * std::bit_cast<float>(static_cast<std::uint32_t>(k + 127) << 23);
}
} // namespace detail

/// `e` to the power `x`, from additions and multiplications only, the same in every language.
/// Within 2 units in the last place of the true value; 0 below -103, infinity above 88.7.
[[nodiscard]] inline float exp(float x) noexcept {
    ACKEE_MATHF_NO_CONTRACT
    if (std::isnan(x)) {
        return x;
    }
    if (x > 88.72f) {
        return std::numeric_limits<float>::infinity();
    }
    if (x < -103.0f) {
        return 0.0f;
    }
    const float scaled = x * detail::log2_e;
    const float k = std::floor(scaled + 0.5f);
    const float hi = k * detail::ln2_hi;
    const float lo = k * detail::ln2_lo;
    float r = x - hi;
    r = r - lo;
    float p = 1.0f / 5040.0f;
    p *= r;
    p += 1.0f / 720.0f;
    p *= r;
    p += 1.0f / 120.0f;
    p *= r;
    p += 1.0f / 24.0f;
    p *= r;
    p += 1.0f / 6.0f;
    p *= r;
    p += 0.5f;
    p *= r;
    p += 1.0f;
    p *= r;
    p += 1.0f;
    return detail::scale_by_power_of_two(p, static_cast<std::int32_t>(k));
}

/// How far toward its target a value moving at `speed` gets in `dt` seconds: 1 - e^(-speed*dt).
/// A speed of 0 or less snaps (1); a step of 0 or less stays (0).
[[nodiscard]] inline float interp_alpha(float dt, float speed) noexcept {
    ACKEE_MATHF_NO_CONTRACT
    if (!(speed > 0.0f)) {
        return 1.0f;
    }
    if (!(dt > 0.0f)) {
        return 0.0f;
    }
    const float rate = speed * dt;
    return 1.0f - exp(-rate);
}

/// `current` moved toward `target` for `dt` seconds at `speed`, independently of the frame rate.
[[nodiscard]] inline float interp_to(float current, float target, float dt, float speed) noexcept {
    ACKEE_MATHF_NO_CONTRACT
    const float alpha = interp_alpha(dt, speed);
    const float gap = target - current;
    const float moved = gap * alpha;
    return current + moved;
}

/// `interp_to` for a 2D vector, component by component.
[[nodiscard]] inline Vec2 interp_to(Vec2 current, Vec2 target, float dt, float speed) noexcept {
    const float alpha = interp_alpha(dt, speed);
    const auto one = [alpha](float c, float t) {
        ACKEE_MATHF_NO_CONTRACT
        const float gap = t - c;
        const float moved = gap * alpha;
        return c + moved;
    };
    return Vec2{one(current.x, target.x), one(current.y, target.y)};
}

/// `interp_to` for a 3D vector, component by component.
[[nodiscard]] inline Vec3 interp_to(Vec3 current, Vec3 target, float dt, float speed) noexcept {
    const float alpha = interp_alpha(dt, speed);
    const auto one = [alpha](float c, float t) {
        ACKEE_MATHF_NO_CONTRACT
        const float gap = t - c;
        const float moved = gap * alpha;
        return c + moved;
    };
    return Vec3{one(current.x, target.x), one(current.y, target.y), one(current.z, target.z)};
}

namespace detail {
[[nodiscard]] inline float dot3(Vec3 a, Vec3 b) noexcept {
    ACKEE_MATHF_NO_CONTRACT
    const float x = a.x * b.x;
    const float y = a.y * b.y;
    const float z = a.z * b.z;
    return x + y + z;
}

[[nodiscard]] inline float dot4(Quat a, Quat b) noexcept {
    ACKEE_MATHF_NO_CONTRACT
    const float x = a.x * b.x;
    const float y = a.y * b.y;
    const float z = a.z * b.z;
    const float w = a.w * b.w;
    return x + y + z + w;
}

[[nodiscard]] inline Quat normalize4(Quat q) noexcept {
    const float length = std::sqrt(dot4(q, q));
    if (!(length > 0.0f)) {
        return Quat{};
    }
    const float inv = 1.0f / length;
    return Quat{q.x * inv, q.y * inv, q.z * inv, q.w * inv};
}

[[nodiscard]] inline Vec3 scale3(Vec3 v, float s) noexcept { return Vec3{v.x * s, v.y * s, v.z * s}; }

[[nodiscard]] inline Vec3 cross3(Vec3 a, Vec3 b) noexcept {
    ACKEE_MATHF_NO_CONTRACT
    return Vec3{a.y * b.z - a.z * b.y, a.z * b.x - a.x * b.z, a.x * b.y - a.y * b.x};
}

[[nodiscard]] inline Quat axis_angle(Vec3 axis, float angle) noexcept {
    const float length = std::sqrt(dot3(axis, axis));
    if (!(length > 0.0f)) {
        return Quat{};
    }
    const float inv = 1.0f / length;
    const float half = angle * 0.5f;
    const auto [s, c] = ackee::detail::sin_cos(half);
    return Quat{axis.x * inv * s, axis.y * inv * s, axis.z * inv * s, c};
}

[[nodiscard]] inline Quat mul_quat(Quat a, Quat b) noexcept {
    ACKEE_MATHF_NO_CONTRACT
    return Quat{
        a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
        a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
        a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
        a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
    };
}
} // namespace detail

/// A rotation turned toward `target` for `dt` seconds at `speed`, independently of the frame
/// rate, along the shorter way round (a normalized blend, which needs no inverse cosine).
[[nodiscard]] inline Quat interp_to(Quat current, Quat target, float dt, float speed) noexcept {
    ACKEE_MATHF_NO_CONTRACT
    const float alpha = interp_alpha(dt, speed);
    if (detail::dot4(current, target) < 0.0f) {
        target = Quat{-target.x, -target.y, -target.z, -target.w};
    }
    const float keep = 1.0f - alpha;
    const auto one = [keep, alpha](float c, float t) {
        const float a = c * keep;
        const float b = t * alpha;
        return a + b;
    };
    return detail::normalize4(Quat{one(current.x, target.x), one(current.y, target.y), one(current.z, target.z),
                                   one(current.w, target.w)});
}

/// `v` bounced off a surface with unit normal `normal`.
[[nodiscard]] inline Vec3 reflect(Vec3 v, Vec3 normal) noexcept {
    const float d = detail::dot3(v, normal);
    const float twice = 2.0f * d;
    const Vec3 n = detail::scale3(normal, twice);
    return Vec3{v.x - n.x, v.y - n.y, v.z - n.z};
}

/// The part of `v` along `onto`; zero when `onto` is zero.
[[nodiscard]] inline Vec3 project(Vec3 v, Vec3 onto) noexcept {
    const float length_squared = detail::dot3(onto, onto);
    if (!(length_squared > 0.0f)) {
        return Vec3{};
    }
    const float d = detail::dot3(v, onto);
    const float t = d / length_squared;
    return detail::scale3(onto, t);
}

/// The part of `v` across the plane with normal `normal`.
[[nodiscard]] inline Vec3 project_on_plane(Vec3 v, Vec3 normal) noexcept {
    const Vec3 along = project(v, normal);
    return Vec3{v.x - along.x, v.y - along.y, v.z - along.z};
}

/// The angle between two vectors in radians, 0 when either is zero (not fingerprinted).
[[nodiscard]] inline float angle(Vec3 a, Vec3 b) noexcept {
    const float lengths = detail::dot3(a, a) * detail::dot3(b, b);
    if (!(lengths > 0.0f)) {
        return 0.0f;
    }
    const float cos = detail::dot3(a, b) / std::sqrt(lengths);
    return std::acos(std::clamp(cos, -1.0f, 1.0f));
}

/// `v` shortened to `max` when it is longer.
[[nodiscard]] inline Vec3 clamp_length(Vec3 v, float max) noexcept {
    const float length = std::sqrt(detail::dot3(v, v));
    if (length > max && length > 0.0f) {
        const float s = max / length;
        return detail::scale3(v, s);
    }
    return v;
}

/// `v` shortened to `max` when it is longer.
[[nodiscard]] inline Vec2 clamp_length(Vec2 v, float max) noexcept {
    ACKEE_MATHF_NO_CONTRACT
    const float x = v.x * v.x;
    const float y = v.y * v.y;
    const float length = std::sqrt(x + y);
    if (length > max && length > 0.0f) {
        const float s = max / length;
        return Vec2{v.x * s, v.y * s};
    }
    return v;
}

/// `q` turning `v`, as `Quat::rotate` writes it.
[[nodiscard]] inline Vec3 rotate(Quat q, Vec3 v) noexcept {
    ACKEE_MATHF_NO_CONTRACT
    const Vec3 axis{q.x, q.y, q.z};
    const Vec3 t = detail::scale3(detail::cross3(axis, v), 2.0f);
    const Vec3 along = detail::scale3(t, q.w);
    const Vec3 turned{v.x + along.x, v.y + along.y, v.z + along.z};
    const Vec3 c = detail::cross3(axis, t);
    return Vec3{turned.x + c.x, turned.y + c.y, turned.z + c.z};
}

/// `point` turned `angle` radians about `axis` through `pivot` (not fingerprinted).
[[nodiscard]] inline Vec3 rotate_around(Vec3 point, Vec3 pivot, Vec3 axis, float angle) noexcept {
    const Quat q = detail::axis_angle(axis, angle);
    const Vec3 r = rotate(q, Vec3{point.x - pivot.x, point.y - pivot.y, point.z - pivot.z});
    return Vec3{pivot.x + r.x, pivot.y + r.y, pivot.z + r.z};
}

/// Which way -Z (the engine's forward) points after `q`.
[[nodiscard]] inline Vec3 forward(Quat q) noexcept { return rotate(q, Vec3{0.0f, 0.0f, -1.0f}); }
/// Which way +X points after `q`.
[[nodiscard]] inline Vec3 right(Quat q) noexcept { return rotate(q, Vec3{1.0f, 0.0f, 0.0f}); }
/// Which way +Y points after `q`.
[[nodiscard]] inline Vec3 up(Quat q) noexcept { return rotate(q, Vec3{0.0f, 1.0f, 0.0f}); }

/// The rotation from {pitch, yaw, roll} in radians: roll about Z, then pitch about X, then yaw
/// about Y (glam's `EulerRot::YXZ`). Not fingerprinted.
[[nodiscard]] inline Quat quat_from_euler(Vec3 euler) noexcept {
    const Quat yaw = detail::axis_angle(Vec3{0.0f, 1.0f, 0.0f}, euler.y);
    const Quat pitch = detail::axis_angle(Vec3{1.0f, 0.0f, 0.0f}, euler.x);
    const Quat roll = detail::axis_angle(Vec3{0.0f, 0.0f, 1.0f}, euler.z);
    return detail::mul_quat(detail::mul_quat(yaw, pitch), roll);
}

/// {pitch, yaw, roll} in radians for a rotation, inverting `quat_from_euler`. Not fingerprinted.
[[nodiscard]] inline Vec3 quat_to_euler(Quat q) noexcept {
    ACKEE_MATHF_NO_CONTRACT
    const float sin_pitch = 2.0f * (q.w * q.x - q.y * q.z);
    const float pitch = std::asin(std::clamp(sin_pitch, -1.0f, 1.0f));
    const float yaw = std::atan2(2.0f * (q.w * q.y + q.x * q.z), 1.0f - 2.0f * (q.x * q.x + q.y * q.y));
    const float roll = std::atan2(2.0f * (q.w * q.z + q.x * q.y), 1.0f - 2.0f * (q.x * q.x + q.z * q.z));
    return Vec3{pitch, yaw, roll};
}

/// A random stream a caller owns: SplitMix64 over a 64-bit state, so one component's draws never
/// shift another's, and the same seed gives the same draws in every language.
struct Stream {
    std::uint64_t state = 0;

    [[nodiscard]] std::uint64_t next_u64() noexcept {
        state += 0x9E3779B97F4A7C15ull;
        std::uint64_t z = state;
        z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ull;
        z = (z ^ (z >> 27)) * 0x94D049BB133111EBull;
        return z ^ (z >> 31);
    }

    /// In [0, 1), with 24 bits.
    [[nodiscard]] float unit() noexcept {
        const auto bits = static_cast<std::uint32_t>(next_u64() >> 40);
        return static_cast<float>(bits) * (1.0f / 16777216.0f);
    }

    /// In [min, max], either order.
    [[nodiscard]] std::int32_t int_in_range(std::int32_t min, std::int32_t max) noexcept {
        const std::int64_t low = min <= max ? min : max;
        const std::int64_t high = min <= max ? max : min;
        const auto span = static_cast<std::uint64_t>(high - low + 1);
        const std::uint64_t offset = next_u64() % span;
        return static_cast<std::int32_t>(low + static_cast<std::int64_t>(offset));
    }

    /// In [min, max).
    [[nodiscard]] float float_in_range(float min, float max) noexcept {
        ACKEE_MATHF_NO_CONTRACT
        const float t = unit();
        const float span = max - min;
        const float moved = span * t;
        return min + moved;
    }

    [[nodiscard]] bool boolean() noexcept { return (next_u64() >> 63) == 1; }

    /// A direction spread evenly over the sphere.
    [[nodiscard]] Vec3 unit_vector() noexcept {
        for (;;) {
            const float x = float_in_range(-1.0f, 1.0f);
            const float y = float_in_range(-1.0f, 1.0f);
            const float z = float_in_range(-1.0f, 1.0f);
            const Vec3 p{x, y, z};
            const float length_squared = detail::dot3(p, p);
            if (length_squared > 1.0e-6f && length_squared <= 1.0f) {
                const float inv = 1.0f / std::sqrt(length_squared);
                return detail::scale3(p, inv);
            }
        }
    }

    /// A point in the box between two corners.
    [[nodiscard]] Vec3 point_in_box(Vec3 min, Vec3 max) noexcept {
        const float x = float_in_range(min.x, max.x);
        const float y = float_in_range(min.y, max.y);
        const float z = float_in_range(min.z, max.z);
        return Vec3{x, y, z};
    }
};

/// FNV-1a over the bits of every fingerprinted function at a spread of inputs: what the engine
/// and the Rust SDK pin too (`ackee::mathf::fingerprint` in Rust).
[[nodiscard]] inline std::uint32_t fingerprint() noexcept {
    ACKEE_MATHF_NO_CONTRACT
    std::uint32_t hash = 0x811c9dc5u;
    const auto feed = [&hash](float value) {
        const std::uint32_t bits = std::bit_cast<std::uint32_t>(value);
        for (int byte = 0; byte < 4; ++byte) {
            hash ^= (bits >> (8 * byte)) & 0xFFu;
            hash *= 0x01000193u;
        }
    };
    const auto feed3 = [&feed](Vec3 v) {
        feed(v.x);
        feed(v.y);
        feed(v.z);
    };
    const auto flag = [](bool b) { return b ? 1.0f : 0.0f; };
    for (const float x : {-7.25f, -1.0f, -0.33333334f, 0.0f, 0.1f, 0.5f, 1.0f, 2.75f, 100.0f}) {
        feed(sign(x));
        feed(static_cast<float>(sign_i32(static_cast<std::int32_t>(x))));
        feed(frac(x));
        feed(wrap(x, -1.5f, 2.25f));
        feed(map_range(x, -2.0f, 3.0f, 10.0f, -10.0f));
        feed(map_range_clamped(x, -2.0f, 3.0f, 10.0f, -10.0f));
        feed(flag(in_range(x, -1.0f, 1.0f, true, false)));
        feed(flag(nearly_equal(x, 0.1f, 1.0e-3f)));
        feed(smooth_step(-1.0f, 2.0f, x));
        feed(step(0.5f, x));
        feed(exp(x));
        feed(interp_alpha(x, 3.0f));
        feed(interp_to(x, 4.0f, 1.0f / 60.0f, 5.0f));
        const Vec3 v{x, 1.0f - x, 0.5f * x};
        const Vec3 n{0.0f, 1.0f, 0.0f};
        const Vec2 moved2 = interp_to(Vec2{v.x, v.y}, Vec2{3.0f, -2.0f}, 0.1f, 2.0f);
        feed(moved2.x);
        feed(moved2.y);
        feed3(interp_to(v, Vec3{3.0f, -2.0f, 1.0f}, 0.1f, 2.0f));
        feed3(reflect(v, n));
        feed3(project(v, Vec3{1.0f, 2.0f, 2.0f}));
        feed3(project_on_plane(v, Vec3{1.0f, 2.0f, 2.0f}));
        feed3(clamp_length(v, 1.5f));
        const Vec2 short2 = clamp_length(Vec2{v.x, v.y}, 1.5f);
        feed(short2.x);
        feed(short2.y);
        const Quat q = detail::normalize4(Quat{x, 0.25f, -0.5f, 1.0f});
        const Quat turned = interp_to(Quat{}, q, 0.05f, 4.0f);
        feed(turned.x);
        feed(turned.y);
        feed(turned.z);
        feed(turned.w);
        feed3(forward(q));
        feed3(right(q));
        feed3(up(q));
    }
    for (const float x : {-200.0f, -103.5f, -87.5f, -20.0f, 20.0f, 88.0f, 89.0f}) {
        feed(exp(x));
    }
    Stream stream{0xACE};
    for (int i = 0; i < 16; ++i) {
        feed(static_cast<float>(stream.int_in_range(-5, 12)));
        feed(stream.float_in_range(-2.0f, 3.0f));
        feed(flag(stream.boolean()));
        feed3(stream.unit_vector());
        feed3(stream.point_in_box(Vec3{-1.0f, 0.0f, 2.0f}, Vec3{1.0f, 4.0f, 3.0f}));
    }
    return hash;
}

/// The fingerprint the engine and the Rust SDK pin.
inline constexpr std::uint32_t fingerprint_value = 0x6ab8bbafu;

} // namespace mathf
} // namespace ackee

#if defined(__GNUC__) && !defined(__clang__) && !defined(ACKEE_BUILDING_MODULE)
#pragma GCC pop_options
#endif
