// Slides its entity back and forth along X about where it started, on an eased triangle wave of
// the elapsed time, so the world-space noise moves across its surface: plain arithmetic, so every
// language puts it in the same place. Same behaviour as Drift in samples/dissolve_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <cmath>

class Drift : public ackee::Component {
    ACKEE_COMPONENT(Drift)
public:
    // How far either side of its rest it goes, in metres.
    ACKEE_PROPERTY(float, distance) = 0.3f;
    // Seconds for one swing there and back.
    ACKEE_PROPERTY(float, seconds) = 4.0f;

    void on_begin_play() override { rest_ = get_transform().translation.x; }

    void on_tick(float) override {
        const float x = rest_ + distance * offset(static_cast<float>(elapsed()));
        auto t = transform();
        t->translation.x = x;
    }

private:
    float rest_ = 0.0f;

    float offset(float elapsed_seconds) const {
        const float t = elapsed_seconds / std::max(seconds.get(), 0.1f);
        const float wave = std::fabs(2.0f * (t - std::floor(t)) - 1.0f);
        const float eased = wave * wave * (3.0f - 2.0f * wave);
        return 2.0f * eased - 1.0f;
    }
};
ACKEE_REGISTER(Drift);
