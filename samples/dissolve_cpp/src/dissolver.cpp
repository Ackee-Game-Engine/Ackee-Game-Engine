// Burns everything with the dissolve graph away and back: the global material parameter
// `dissolve`, from a little below 0 (whole) to a little above 1 (gone) and back, as a triangle
// wave of the elapsed time -- plain arithmetic, so every language computes the same value. Same
// behaviour as Dissolver in samples/dissolve_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <cmath>

class Dissolver : public ackee::Component {
    ACKEE_COMPONENT(Dissolver)
public:
    // Seconds for a full cycle: whole, gone, whole again.
    ACKEE_PROPERTY(float, seconds) = 6.0f;

    void on_tick(float) override {
        const float value = amount(static_cast<float>(elapsed()));
        const float parameter[4] = {value, value, value, value};
        set_material_parameter("dissolve", parameter);
    }

private:
    float amount(float elapsed_seconds) const {
        const float t = elapsed_seconds / std::max(seconds.get(), 0.1f);
        const float wave = std::fabs(2.0f * (t - std::floor(t)) - 1.0f);
        return 1.1f - 1.2f * wave;
    }
};
ACKEE_REGISTER(Dissolver);
