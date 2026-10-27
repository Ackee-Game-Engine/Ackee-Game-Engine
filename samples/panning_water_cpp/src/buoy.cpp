// Bobs its entity up and down about where it started, on an eased triangle wave of the elapsed
// time: plain arithmetic, so every language moves it to the same place. Same behaviour as Buoy
// in samples/panning_water_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <cmath>

class Buoy : public ackee::Component {
    ACKEE_COMPONENT(Buoy)
public:
    // How far above and below its rest it goes, in metres.
    ACKEE_PROPERTY(float, height) = 0.1f;
    // Seconds for one bob: up, down and up again.
    ACKEE_PROPERTY(float, seconds) = 2.5f;

    void on_begin_play() override { rest_ = get_transform().translation.y; }

    void on_tick(float) override {
        const float y = rest_ + height * offset(static_cast<float>(elapsed()));
        auto t = transform();
        t->translation.y = y;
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
ACKEE_REGISTER(Buoy);
