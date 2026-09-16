// Constants the terrain sample's components share, matching samples/terrain_rust/src/lib.rs.
//
// Both languages must produce the same numbers frame for frame (the parity run compares
// them), so the code uses sin and cos rather than quaternion helpers and keeps every value
// that carries across a frame in a property.
#pragma once

#include <ackee/ackee.hpp>

namespace island {

/// The water surface in meters, as the level places the sea plane.
inline constexpr float sea_level = 12.0f;
/// Meters walked between footsteps.
inline constexpr float stride = 2.1f;
/// How long a boulder may rest before it goes back to the top, in seconds.
inline constexpr float boulder_rest = 4.0f;
/// Degrees to radians.
inline constexpr float radians = 3.14159265358979323846f / 180.0f;

} // namespace island
