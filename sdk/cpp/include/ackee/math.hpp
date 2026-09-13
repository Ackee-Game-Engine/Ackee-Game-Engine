// Ackee C++ SDK — math types (layout-compatible with the C ABI).
#pragma once

#include "config.hpp"

#include <cmath>

#include "ackee_api.h" // C header: plain data types only

namespace ackee {

struct Vec3 {
    float x = 0.0f;
    float y = 0.0f;
    float z = 0.0f;

    [[nodiscard]] static constexpr Vec3 zero() noexcept { return {0.0f, 0.0f, 0.0f}; }
    [[nodiscard]] static constexpr Vec3 one() noexcept { return {1.0f, 1.0f, 1.0f}; }
    [[nodiscard]] static constexpr Vec3 up() noexcept { return {0.0f, 1.0f, 0.0f}; }
    /// Forward is -Z, as in the engine.
    [[nodiscard]] static constexpr Vec3 forward() noexcept { return {0.0f, 0.0f, -1.0f}; }

    [[nodiscard]] constexpr float dot(Vec3 o) const noexcept { return x * o.x + y * o.y + z * o.z; }
    [[nodiscard]] constexpr Vec3 cross(Vec3 o) const noexcept {
        return {y * o.z - z * o.y, z * o.x - x * o.z, x * o.y - y * o.x};
    }
    [[nodiscard]] float length() const noexcept { return std::sqrt(dot(*this)); }
    [[nodiscard]] Vec3 normalized() const noexcept {
        const float len = length();
        return len > 0.0f ? Vec3{x / len, y / len, z / len} : Vec3{};
    }

    constexpr Vec3& operator+=(Vec3 o) noexcept { x += o.x; y += o.y; z += o.z; return *this; }
    constexpr Vec3& operator-=(Vec3 o) noexcept { x -= o.x; y -= o.y; z -= o.z; return *this; }
    constexpr Vec3& operator*=(float s) noexcept { x *= s; y *= s; z *= s; return *this; }

    // Written out rather than `= default` (MSVC module importers; see version.hpp).
    friend constexpr bool operator==(Vec3 a, Vec3 b) noexcept { return a.x == b.x && a.y == b.y && a.z == b.z; }
    friend constexpr Vec3 operator+(Vec3 a, Vec3 b) noexcept { return a += b; }
    friend constexpr Vec3 operator-(Vec3 a, Vec3 b) noexcept { return a -= b; }
    friend constexpr Vec3 operator-(Vec3 a) noexcept { return {-a.x, -a.y, -a.z}; }
    friend constexpr Vec3 operator*(Vec3 a, float s) noexcept { return a *= s; }
    friend constexpr Vec3 operator*(float s, Vec3 a) noexcept { return a *= s; }
};

struct Quat {
    float x = 0.0f;
    float y = 0.0f;
    float z = 0.0f;
    float w = 1.0f;

    [[nodiscard]] static constexpr Quat identity() noexcept { return {}; }
    [[nodiscard]] static Quat from_axis_angle(Vec3 axis, float radians) noexcept {
        const Vec3 a = axis.normalized();
        const float s = std::sin(radians * 0.5f);
        return {a.x * s, a.y * s, a.z * s, std::cos(radians * 0.5f)};
    }
    [[nodiscard]] static Quat from_rotation_x(float radians) noexcept { return from_axis_angle({1, 0, 0}, radians); }
    [[nodiscard]] static Quat from_rotation_y(float radians) noexcept { return from_axis_angle({0, 1, 0}, radians); }
    [[nodiscard]] static Quat from_rotation_z(float radians) noexcept { return from_axis_angle({0, 0, 1}, radians); }

    [[nodiscard]] Quat normalized() const noexcept {
        const float len = std::sqrt(x * x + y * y + z * z + w * w);
        return len > 0.0f ? Quat{x / len, y / len, z / len, w / len} : Quat{};
    }

    /// Rotates a vector.
    [[nodiscard]] constexpr Vec3 rotate(Vec3 v) const noexcept {
        const Vec3 q{x, y, z};
        const Vec3 t = q.cross(v) * 2.0f;
        return v + t * w + q.cross(t);
    }

    /// Hamilton product: `a * b` applies `b` first, then `a`.
    friend constexpr Quat operator*(Quat a, Quat b) noexcept {
        return {
            a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
            a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
            a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
            a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
        };
    }
    friend constexpr bool operator==(Quat a, Quat b) noexcept {
        return a.x == b.x && a.y == b.y && a.z == b.z && a.w == b.w;
    }
};

struct Transform {
    Vec3 translation{};
    Quat rotation{};
    Vec3 scale{1.0f, 1.0f, 1.0f};

    /// Applies a world-space rotation (matches the engine's `Transform::rotate`).
    void rotate(Quat q) noexcept { rotation = (q * rotation).normalized(); }
    void rotate_x(float radians) noexcept { rotate(Quat::from_rotation_x(radians)); }
    void rotate_y(float radians) noexcept { rotate(Quat::from_rotation_y(radians)); }
    void rotate_z(float radians) noexcept { rotate(Quat::from_rotation_z(radians)); }
    [[nodiscard]] constexpr Vec3 forward() const noexcept { return rotation.rotate(Vec3::forward()); }

    [[nodiscard]] static constexpr Transform from_abi(const AckeeTransform& t) noexcept {
        return {
            {t.translation.x, t.translation.y, t.translation.z},
            {t.rotation.x, t.rotation.y, t.rotation.z, t.rotation.w},
            {t.scale.x, t.scale.y, t.scale.z},
        };
    }
    [[nodiscard]] constexpr AckeeTransform to_abi() const noexcept {
        return {
            {translation.x, translation.y, translation.z},
            {rotation.x, rotation.y, rotation.z, rotation.w},
            {scale.x, scale.y, scale.z},
        };
    }
};

// The SDK and the engine agree on these layouts (also asserted in crates/ackee_script_api).
static_assert(sizeof(AckeeEntity) == 8);
static_assert(sizeof(AckeeTransform) == 40);
static_assert(sizeof(Vec3) == 12 && sizeof(Quat) == 16 && sizeof(Transform) == 40);

} // namespace ackee
