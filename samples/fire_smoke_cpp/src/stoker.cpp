// Throws `count` embers from the fire's ember emitter (`<entity>/embers`) at the start of each
// `interval` seconds of the elapsed time: plain arithmetic on the elapsed time, so every language
// bursts on the same frames. Same behaviour as Stoker in samples/fire_smoke_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <cmath>
#include <cstdint>

class Stoker : public ackee::Component {
    ACKEE_COMPONENT(Stoker)
public:
    // Seconds between showers.
    ACKEE_PROPERTY(float, interval) = 1.0f;
    // Embers a shower.
    ACKEE_PROPERTY(std::uint32_t, count) = 24;

    void on_tick(float) override {
        const std::int64_t now = beat(elapsed());
        if (now <= last_beat_) {
            return;
        }
        last_beat_ = now;
        if (const auto embers = find_entity("Fire/embers")) {
            burst_particles(*embers, count.get());
        }
    }

private:
    std::int64_t last_beat_ = 0;

    // Which beat `elapsed_seconds` is in.
    std::int64_t beat(double elapsed_seconds) const {
        const double interval_seconds = static_cast<double>(std::max(interval.get(), 0.1f));
        return static_cast<std::int64_t>(std::floor(elapsed_seconds / interval_seconds));
    }
};
ACKEE_REGISTER(Stoker);
