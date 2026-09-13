// Ackee C++ SDK — SDK and ABI version information.
#pragma once

#include "config.hpp"

#include <compare>
#include <cstdint>

#include "ackee_api.h" // C header: plain data types only

namespace ackee {

// Version of the C ABI this SDK targets (from the generated ackee_api.h).
struct ApiVersion {
    std::uint32_t major;
    std::uint32_t minor;

    // Written out rather than `= default`: MSVC (19.44) cannot synthesize
    // defaulted comparisons for importers of the `ackee` module (C3774/ICE).
    [[nodiscard]] friend constexpr bool operator==(ApiVersion a, ApiVersion b) noexcept {
        return a.major == b.major && a.minor == b.minor;
    }
    [[nodiscard]] friend constexpr std::strong_ordering operator<=>(ApiVersion a,
                                                                    ApiVersion b) noexcept {
        if (const auto c = a.major <=> b.major; c != 0) {
            return c;
        }
        return a.minor <=> b.minor;
    }

    [[nodiscard]] constexpr std::uint32_t packed() const noexcept { return (major << 16) | minor; }

    // A module is compatible with a host if the major versions match and the
    // host provides at least the minor version the module was built against.
    [[nodiscard]] constexpr bool is_compatible_with_host(ApiVersion host) const noexcept {
        return major == host.major && minor <= host.minor;
    }
};

inline constexpr ApiVersion api_version{.major = ACKEE_API_VERSION_MAJOR, .minor = ACKEE_API_VERSION_MINOR};

inline constexpr const char* sdk_version = "0.1.0";

} // namespace ackee
