// Numbers the character studio's two components share. They match the constants at the top of
// samples/character_rust/src/lib.rs, so both versions of the sample behave identically.
#pragma once

#include <ackee/ackee.hpp>

#include <cmath>
#include <numbers>

namespace studio {

/// How fast the walk clip carries the character, in metres a second. Its 1.2 s cycle is two
/// 0.66 m steps, so moving it at anything else would slide the feet.
inline constexpr float walk_speed = 1.10f;
/// Degrees a second the character turns back to face the front once it stops walking.
inline constexpr float turn_speed = 180.0f;

/// Framing: how far the camera sits from the character, how high it is, and the height it
/// looks at — for the whole figure and for the portrait.
inline constexpr float full[3] = {3.05f, 1.25f, 0.95f};
inline constexpr float portrait[3] = {0.72f, 1.645f, 1.605f};

inline constexpr float degrees_to_radians = std::numbers::pi_v<float> / 180.0f;
inline constexpr float radians_to_degrees = 180.0f / std::numbers::pi_v<float>;

/// Wraps degrees into 0 to 360, the same way `wrap_turn` does in the Rust sample.
[[nodiscard]] inline float wrap_turn(float degrees) noexcept {
    if (degrees >= 360.0f) {
        return degrees - 360.0f;
    }
    if (degrees < 0.0f) {
        return degrees + 360.0f;
    }
    return degrees;
}

/// The shortest way round from `degrees` to zero, in degrees.
[[nodiscard]] inline float shortest_turn(float degrees) noexcept {
    float delta = -degrees;
    while (delta > 180.0f) {
        delta -= 360.0f;
    }
    while (delta < -180.0f) {
        delta += 360.0f;
    }
    return delta;
}

/// The three poses the character holds, in the order the number keys pick them.
inline constexpr const char* poses[3] = {"Idle", "Greet", "Walk"};
inline constexpr std::uint32_t walk_pose = 2;

// When the figure reaches out (Phase 65), how long it takes and how long it holds, in seconds;
// and where its right hand goes, from where it stands.
inline constexpr float reach_start = 0.5f;
inline constexpr float reach_ease = 0.4f;
inline constexpr float reach_hold = 0.8f;
inline constexpr ackee::Vec3 reach_offset{-0.25f, 1.15f, 0.35f};

/// Smoothstep.
[[nodiscard]] inline float eased(float t) noexcept {
    t = t < 0.0f ? 0.0f : (t > 1.0f ? 1.0f : t);
    return t * t * (3.0f - 2.0f * t);
}

} // namespace studio
