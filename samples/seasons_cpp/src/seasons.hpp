// Constants the seasons sample's components share, matching samples/seasons_rust/src/lib.rs.
//
// Both languages must produce the same numbers frame for frame (the parity run compares them),
// so the code uses sin, cos and atan2 rather than quaternion helpers, keeps every value that
// carries across a frame in a property, and works in `float` throughout.
#pragma once

#include <ackee/ackee.hpp>

#include <array>
#include <cmath>
#include <cstddef>
#include <string_view>

namespace seasons {

/// The waypoints of the walk, closed back to the first. They repeat
/// `crates/ackee_engine/examples/make_seasons_assets/main.rs`, and `--survey` on the generator
/// prints the ground at each of them.
inline constexpr std::array<std::array<float, 2>, 7> walk{{
    {0.5f, 161.0f},
    {2.8f, 167.0f},
    {5.2f, 167.8f},
    {5.2f, 182.0f},
    {5.2f, 166.6f},
    {-4.5f, 160.0f},
    {-4.0f, 152.5f},
}};

/// Where the pier's deck is: its middle along X, how wide half of it is, the Z it starts and ends
/// at, and how high the planks are. `Walker` stands on this rather than on the ground.
inline constexpr float pier_x = 5.2f;
inline constexpr float pier_half_width = 1.2f;
inline constexpr float pier_from = 166.0f;
inline constexpr float pier_to = 186.0f;
inline constexpr float pier_deck = 6.1f;
/// Metres at the landward end over which the walk climbs from the beach onto the deck, so that a
/// foot does not teleport up the step.
inline constexpr float pier_ramp = 1.6f;

/// Snow lies deeper than this and every footstep is a footstep in snow, whatever is under it.
/// A proxy for the surface grid, which has no ABI yet; samples/seasons_rust/src/lib.rs says what
/// that costs and why it is good enough here.
inline constexpr float snow_underfoot = 0.5f;

/// How near and how far a footstep is heard: full within twelve metres, gone at eighty. The
/// camera watches from about twenty-five.
inline constexpr float footstep_near = 12.0f;
inline constexpr float footstep_far = 80.0f;

/// One step of the forecast: the second it happens at, the preset, how long the change takes,
/// and the strikes a minute to ask for once it has arrived (zero leaves the preset's own alone).
struct Step {
    float at;
    std::string_view preset;
    float over;
    float rate;
};

/// The script. samples/seasons_rust/src/lib.rs says why the storm's rate is raised.
inline constexpr std::array<Step, 5> forecast{{
    {0.0f, "clear", 0.0f, 0.0f},
    {2.0f, "drizzle", 2.0f, 0.0f},
    {6.0f, "storm", 2.5f, 120.0f},
    {16.0f, "overcast", 3.0f, 0.0f},
    {21.0f, "blizzard", 4.0f, 0.0f},
}};

/// What the HUD calls each of them.
inline constexpr std::array<const char*, 5> forecast_names{
    {"CLEAR", "RAIN", "STORM", "CLEARING", "SNOW"}};

/// The length of one leg of the loop, in metres.
inline float leg_length(std::size_t leg) {
    const auto& from = walk[leg];
    const auto& to = walk[(leg + 1) % walk.size()];
    const float dx = to[0] - from[0];
    const float dz = to[1] - from[1];
    const float length = std::sqrt(dx * dx + dz * dz);
    return length > 0.001f ? length : 0.001f;
}

/// Whether a point is over the pier's deck.
inline bool on_pier(float x, float z) {
    return std::fabs(x - pier_x) <= pier_half_width && z >= pier_from && z <= pier_to;
}

} // namespace seasons
