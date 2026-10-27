// The co-op survival template (Phase 91a), in C++20: the campfire. The same as `Campfire` in
// samples/starter_survival_rust, operation for operation.
#include <ackee/ackee.hpp>

/// Burns: its fuel runs down (the effect `survival/burn.effect.ron`), and when it is gone the
/// night has won.
class Campfire : public ackee::Component {
    ACKEE_COMPONENT(Campfire)
public:
    ACKEE_PROPERTY(bool, lit) = false;

    void on_tick(float) override {
        const ackee::Entity me = entity();
        if (!lit) {
            lit = true;
            apply_effect(me, "survival/burn.effect.ron", false);
        }
        const float fuel = attribute(me, "fuel").value_or(0.0f);
        set_global("fuel", static_cast<double>(fuel));
        if (fuel <= 0.0f && global("fire_out") < 0.5) {
            set_global("fire_out", 1.0);
            play_sound("sounds/horn.wav", 0.8f);
        }
    }
};
ACKEE_REGISTER(Campfire);
