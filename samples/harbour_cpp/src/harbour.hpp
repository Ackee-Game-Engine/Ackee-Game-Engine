// Constants the harbour sample's components share, matching samples/harbour_rust/src/lib.rs.
//
// Both languages must produce the same numbers frame for frame (the parity run compares
// them), so the code uses sin and cos rather than quaternion helpers and keeps every value
// that carries across a frame in a property.
#pragma once

#include <ackee/ackee.hpp>

#include <cstdint>

namespace harbour {

/// Where the harbour master watches the sea: the middle of the breakwater's mouth.
inline constexpr ackee::Vec3 mouth{0.0f, 0.0f, -60.0f};
/// The tick the storm is called on.
inline constexpr std::uint32_t storm_tick = 60;
/// Seconds the storm takes to come in.
inline constexpr float storm_seconds = 4.0f;
/// Degrees to radians.
inline constexpr float radians = 3.14159265358979323846f / 180.0f;

} // namespace harbour
