// Ackee C++ SDK — math types (layout-compatible with the C ABI).
#pragma once

#include "config.hpp"

#include <cmath>

#include "ackee_api.h" // C header: plain data types only

namespace ackee {

namespace detail {
struct SinCos {
    float sin;
    float cos;
};
/// An angle's sine and cosine. Apple's libm rounds the pair it works out together differently, now
/// and then, from the two worked out apart, and an optimized build turns the second into the first:
/// asked for together, they are the same in every build, and the Rust SDK's.
[[nodiscard]] inline SinCos sin_cos(float radians) noexcept {
#if defined(__APPLE__)
    SinCos out{};
    ::__sincosf(radians, &out.sin, &out.cos);
    return out;
#else
    return {std::sin(radians), std::cos(radians)};
#endif
}
} // namespace detail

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
        // Multiply by the reciprocal (as glam does) so C++ and Rust gameplay agree bit for bit.
        const float len = length();
        if (!(len > 0.0f)) {
            return Vec3{};
        }
        const float inv = 1.0f / len;
        return Vec3{x * inv, y * inv, z * inv};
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

struct Vec2 {
    float x = 0.0f;
    float y = 0.0f;

    friend constexpr bool operator==(Vec2 a, Vec2 b) noexcept { return a.x == b.x && a.y == b.y; }
    friend constexpr Vec2 operator+(Vec2 a, Vec2 b) noexcept { return {a.x + b.x, a.y + b.y}; }
    friend constexpr Vec2 operator-(Vec2 a, Vec2 b) noexcept { return {a.x - b.x, a.y - b.y}; }
    friend constexpr Vec2 operator*(Vec2 a, float s) noexcept { return {a.x * s, a.y * s}; }
};

/// Linear RGBA.
struct Color {
    float r = 1.0f;
    float g = 1.0f;
    float b = 1.0f;
    float a = 1.0f;

    [[nodiscard]] static constexpr Color rgb(float r, float g, float b) noexcept { return {r, g, b, 1.0f}; }
    [[nodiscard]] static constexpr Color rgba(float r, float g, float b, float a) noexcept { return {r, g, b, a}; }
    [[nodiscard]] static constexpr Color white() noexcept { return {1.0f, 1.0f, 1.0f, 1.0f}; }
    [[nodiscard]] static constexpr Color black() noexcept { return {0.0f, 0.0f, 0.0f, 1.0f}; }
    [[nodiscard]] constexpr AckeeColor to_abi() const noexcept { return AckeeColor{r, g, b, a}; }

    friend constexpr bool operator==(Color x, Color y) noexcept {
        return x.r == y.r && x.g == y.g && x.b == y.b && x.a == y.a;
    }
};

/// A rectangle in UI units: top-left corner and size.
struct Rect {
    float x = 0.0f;
    float y = 0.0f;
    float width = 0.0f;
    float height = 0.0f;

    [[nodiscard]] constexpr AckeeRect to_abi() const noexcept { return AckeeRect{x, y, width, height}; }
};

struct Quat {
    float x = 0.0f;
    float y = 0.0f;
    float z = 0.0f;
    float w = 1.0f;

    [[nodiscard]] static constexpr Quat identity() noexcept { return {}; }
    [[nodiscard]] static Quat from_axis_angle(Vec3 axis, float radians) noexcept {
        const Vec3 a = axis.normalized();
        const auto [s, c] = detail::sin_cos(radians * 0.5f);
        return {a.x * s, a.y * s, a.z * s, c};
    }
    [[nodiscard]] static Quat from_rotation_x(float radians) noexcept { return from_axis_angle({1, 0, 0}, radians); }
    [[nodiscard]] static Quat from_rotation_y(float radians) noexcept { return from_axis_angle({0, 1, 0}, radians); }
    [[nodiscard]] static Quat from_rotation_z(float radians) noexcept { return from_axis_angle({0, 0, 1}, radians); }

    [[nodiscard]] Quat normalized() const noexcept {
        const float len = std::sqrt(x * x + y * y + z * z + w * w);
        if (!(len > 0.0f)) {
            return Quat{};
        }
        const float inv = 1.0f / len;
        return Quat{x * inv, y * inv, z * inv, w * inv};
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

    [[nodiscard]] static constexpr Transform from_translation(Vec3 translation) noexcept {
        return {translation, Quat{}, {1.0f, 1.0f, 1.0f}};
    }
    [[nodiscard]] static constexpr Transform from_xyz(float x, float y, float z) noexcept {
        return from_translation({x, y, z});
    }

    /// Applies a world-space rotation (matches the engine's `Transform::rotate`).
    void rotate(Quat q) noexcept { rotation = (q * rotation).normalized(); }
    void rotate_x(float radians) noexcept { rotate(Quat::from_rotation_x(radians)); }
    void rotate_y(float radians) noexcept { rotate(Quat::from_rotation_y(radians)); }
    void rotate_z(float radians) noexcept { rotate(Quat::from_rotation_z(radians)); }
    [[nodiscard]] constexpr Vec3 forward() const noexcept { return rotation.rotate(Vec3::forward()); }

    /// Rotates so the forward axis (-Z) points at `target` (same math as the engine).
    [[nodiscard]] Transform looking_at(Vec3 target, Vec3 up = Vec3::up()) const noexcept {
        return looking_to(target - translation, up);
    }

    /// Rotates so the forward axis (-Z) points along `direction`.
    [[nodiscard]] Transform looking_to(Vec3 direction, Vec3 up = Vec3::up()) const noexcept {
        Vec3 forward = direction.normalized();
        if (forward == Vec3{}) {
            forward = Vec3::forward();
        }
        Vec3 right = up.cross(-forward).normalized();
        if (right == Vec3{}) {
            right = Vec3{1.0f, 0.0f, 0.0f};
        }
        const Vec3 new_up = (-forward).cross(right);
        Transform result = *this;
        result.rotation = quat_from_basis(right, new_up, -forward);
        return result;
    }

    /// Quaternion from orthonormal basis columns (x, y, z), as glam's `Quat::from_mat3`.
    [[nodiscard]] static Quat quat_from_basis(Vec3 x, Vec3 y, Vec3 z) noexcept {
        const float m00 = x.x, m01 = y.x, m02 = z.x;
        const float m10 = x.y, m11 = y.y, m12 = z.y;
        const float m20 = x.z, m21 = y.z, m22 = z.z;
        if (m22 <= 0.0f) {
            const float dif10 = m11 - m00;
            const float omm22 = 1.0f - m22;
            if (dif10 <= 0.0f) {
                const float four_xsq = omm22 - dif10;
                const float inv4x = 0.5f / std::sqrt(four_xsq);
                return {four_xsq * inv4x, (m10 + m01) * inv4x, (m20 + m02) * inv4x, (m21 - m12) * inv4x};
            }
            const float four_ysq = omm22 + dif10;
            const float inv4y = 0.5f / std::sqrt(four_ysq);
            return {(m10 + m01) * inv4y, four_ysq * inv4y, (m21 + m12) * inv4y, (m02 - m20) * inv4y};
        }
        const float sum10 = m11 + m00;
        const float opm22 = 1.0f + m22;
        if (sum10 <= 0.0f) {
            const float four_zsq = opm22 - sum10;
            const float inv4z = 0.5f / std::sqrt(four_zsq);
            return {(m20 + m02) * inv4z, (m21 + m12) * inv4z, four_zsq * inv4z, (m10 - m01) * inv4z};
        }
        const float four_wsq = opm22 + sum10;
        const float inv4w = 0.5f / std::sqrt(four_wsq);
        return {(m21 - m12) * inv4w, (m02 - m20) * inv4w, (m10 - m01) * inv4w, four_wsq * inv4w};
    }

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
