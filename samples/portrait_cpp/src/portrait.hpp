// Numbers and helpers the portrait's seven components share. They match the constants at the
// top of samples/portrait_rust/src/lib.rs, so both versions of the sample behave identically.
#pragma once

#include <ackee/ackee.hpp>

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <numbers>
#include <string_view>

namespace portrait {

/// Where the camera sits: metres from Ada, how high, and the height it looks at.
inline constexpr float radius = 2.45f;
inline constexpr float height = 1.575f;
inline constexpr float target_height = 1.545f;
/// The arc the camera swings through, in degrees either side of straight in front, and how
/// long one swing takes.
inline constexpr float sweep = 30.0f;
inline constexpr float sweep_seconds = 22.0f;

/// How fast the stroll carries Ada, in metres a second, and where it stops along Z.
inline constexpr float stroll_speed = 1.10f;
inline constexpr float stroll_end = -6.5f;

/// The performance, and when it starts on its own if nobody presses anything.
inline constexpr const char* performance_clip = "hello.facecap.ron";
inline constexpr float performance_seconds = 6.0f;
inline constexpr float performance_start = 1.2f;

/// The outfits `Wardrobe` cycles: the two `KHR_materials_variants` the generator adds to the
/// baked model over the dress.
inline constexpr const char* outfits[2] = {"Ivory", "Indigo"};

/// The knockdown: how long she lies there, how long the get-up blend takes, and how long the
/// get-up clip runs after it.
inline constexpr float down_seconds = 1.6f;
inline constexpr float get_up_seconds = 1.0f;
inline constexpr float get_up_clip_seconds = 1.5f;

/// The fan: which way it blows in degrees about Y from +Z, how hard in metres a second, and how
/// long the wind takes to rise or fall when it is switched.
inline constexpr float fan_facing = -12.8f;
inline constexpr float fan_speed = 2.25f;
inline constexpr float fan_ease_seconds = 1.2f;

// When she reaches out (Phase 65), how long she holds it and how long she takes to get there
// and back, in seconds; and where her right hand goes, from where she stands.
inline constexpr float reach_start = 3.0f;
inline constexpr float reach_hold = 1.4f;
inline constexpr float reach_ease = 0.6f;
inline constexpr ackee::Vec3 reach_offset{-0.3f, 1.0f, 0.42f};

/// The character's name in the scene, which is how the components find each other's entities.
inline constexpr const char* ada = "Ada";
inline constexpr const char* camera_name = "Camera";

inline constexpr float degrees_to_radians = std::numbers::pi_v<float> / 180.0f;
inline constexpr float tau = 2.0f * std::numbers::pi_v<float>;

/// A name as a number, the same way `hashed` does it in the Rust sample: FNV-1a over the bytes.
[[nodiscard]] inline double hashed(std::string_view name) noexcept {
    std::uint32_t hash = 0x811c9dc5u;
    for (const char byte : name) {
        hash ^= static_cast<std::uint32_t>(static_cast<unsigned char>(byte));
        hash *= 0x01000193u;
    }
    return static_cast<double>(hash);
}

/// Smoothstep, the easing every component here uses.
[[nodiscard]] inline float eased(float t) noexcept {
    t = std::clamp(t, 0.0f, 1.0f);
    return t * t * (3.0f - 2.0f * t);
}

} // namespace portrait
