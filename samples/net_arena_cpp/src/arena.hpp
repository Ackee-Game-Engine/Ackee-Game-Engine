// Helpers shared by the net arena's components. Same math as samples/net_arena_rust/src/lib.rs:
// sines and cosines rather than quaternion rotation, so both languages compute the same bits.
#pragma once

#include <ackee/ackee.hpp>

#include <array>
#include <cmath>
#include <optional>
#include <string_view>

namespace arena {

inline constexpr float PI = 3.14159265358979323846f;
inline constexpr float RADIANS_PER_DEGREE = PI / 180.0f;
inline constexpr float DEGREES_PER_RADIAN = 180.0f / PI;

// Where the players stand when they spawn: evenly around a circle, facing the middle.
inline constexpr int SPAWN_POINTS = 16;
inline constexpr float SPAWN_RADIUS = 11.0f;
inline constexpr std::array<std::string_view, 3> PICKUPS{"Pickup1", "Pickup2", "Pickup3"};

// The world direction a yaw (degrees left of -Z) faces.
inline ackee::Vec3 forward(float yaw_degrees) {
    const float yaw = yaw_degrees * RADIANS_PER_DEGREE;
    return {-std::sin(yaw), 0.0f, -std::cos(yaw)};
}

// `degrees` brought into [-180, 180), where the replicated yaw is quantized (the same steps
// as Rust's rem_euclid).
inline float wrap_degrees(float degrees) {
    float r = std::fmod(degrees + 180.0f, 360.0f);
    if (r < 0.0f) {
        r += 360.0f;
    }
    return r - 180.0f;
}

// A rotation of `yaw_degrees` about +Y, built from its half-angle sine and cosine.
inline ackee::Quat yaw_rotation(float yaw_degrees) {
    const float half = yaw_degrees * RADIANS_PER_DEGREE * 0.5f;
    return ackee::Quat{0.0f, std::sin(half), 0.0f, std::cos(half)};
}

// Spawn point `slot` (wrapping).
inline ackee::Vec3 spawn_point(int slot) {
    const int wrapped = ((slot % SPAWN_POINTS) + SPAWN_POINTS) % SPAWN_POINTS;
    const float degrees = static_cast<float>(wrapped) * (360.0f / static_cast<float>(SPAWN_POINTS));
    const float angle = degrees * RADIANS_PER_DEGREE;
    return {std::sin(angle) * SPAWN_RADIUS, 1.0f, std::cos(angle) * SPAWN_RADIUS};
}

} // namespace arena
