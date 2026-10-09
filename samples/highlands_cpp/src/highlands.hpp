// Constants the highlands sample's components share, matching samples/highlands_rust/src/lib.rs.
//
// Both languages must produce the same numbers frame for frame (the parity run compares
// them), so the code uses sin and cos rather than quaternion helpers and keeps every value
// that carries across a frame in a property.
#pragma once

#include <ackee/ackee.hpp>

namespace highlands {

/// Metres walked between looks at the ground.
inline constexpr float stride = 2.0f;
/// How far around the walker it counts ferns, in metres.
inline constexpr float fern_reach = 5.0f;
/// Degrees to radians.
inline constexpr float radians = 3.14159265358979323846f / 180.0f;

} // namespace highlands
