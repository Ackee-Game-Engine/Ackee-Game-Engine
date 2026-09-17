// Smoke test: the SDK is usable through `import ackee;` plus the macros header.
//
// Standard headers come before the import: GCC 14 rejects textual includes of headers the
// imported module already pulled in (redefinition errors in <type_traits>).
#include <array>
#include <cstdint>
#include <string_view>

import ackee;
#include <ackee/macros.hpp>

enum class Phase : std::int32_t { Off, On };
ACKEE_ENUM(Phase, Off, On);

struct Timing {
    ACKEE_STRUCT(Timing)
    ACKEE_PROPERTY(float, delay) = 0.25f;
};

class Blinker : public ackee::Component {
    ACKEE_COMPONENT(Blinker)
public:
    ACKEE_PROPERTY(float, interval, ackee::range(0.0, 10.0), ackee::tooltip("Seconds")) = 0.5f;
    ACKEE_PROPERTY(ackee::Vec3, color) = ackee::Vec3::one();
    ACKEE_PROPERTY(Phase, phase, ackee::replicated) = Phase::On;
    ACKEE_PROPERTY(Timing, timing);

    std::int32_t blink(float speed) { return static_cast<std::int32_t>(speed * 2.0f); }

    ACKEE_FUNCTIONS(ACKEE_FUNCTION(blink, ackee::graph, ackee::params("speed")))
    ACKEE_EVENTS(ACKEE_EVENT(blinked, ackee::param<Phase>("phase")))
};

int main() {
    // A host one minor ahead of this SDK, so the comparisons below stay meaningful as
    // the ABI grows.
    constexpr ackee::ApiVersion host{.major = ackee::api_version.major,
                                     .minor = ackee::api_version.minor + 1};
    static_assert(ackee::api_version != host);
    static_assert(ackee::api_version < host);

    Blinker blinker;
    blinker.interval *= 2.0f;
    const bool ok = blinker.interval.get() == 1.0f && blinker.color.get() == ackee::Vec3::one() &&
                    blinker.phase.get() == Phase::On && blinker.timing->delay.get() == 0.25f &&
                    blinker.blink(1.5f) == 3 && Blinker::ackee_type_name[0] == 'B' &&
                    ackee::api_version.is_compatible_with_host(host);
    return ok ? 0 : 1;
}
