// Drops Ada into a ragdoll and brings her back up again. Same behaviour as Knockdown in
// samples/portrait_rust/src/lib.rs.
#include "portrait.hpp"

#include <string>

class Knockdown : public ackee::Component {
    ACKEE_COMPONENT(Knockdown)
public:
    /// Seconds she lies loose before getting up.
    ACKEE_PROPERTY(float, down_seconds) = portrait::down_seconds;
    /// Seconds the ragdoll blends back to the animation over.
    ACKEE_PROPERTY(float, get_up_seconds) = portrait::get_up_seconds;
    /// 0 standing, 1 down, 2 getting up.
    ACKEE_PROPERTY(std::uint32_t, phase) = 0;
    ACKEE_PROPERTY(float, elapsed_seconds) = 0.0f;
    ACKEE_PROPERTY(std::uint32_t, knockdowns) = 0;
    ACKEE_PROPERTY(std::uint32_t, get_ups) = 0;

    void on_tick(float dt) override {
        const ackee::Entity me = entity();
        elapsed_seconds = elapsed_seconds + dt;
        if (phase == 0 && action_pressed("Knock")) {
            ragdoll_set_mode(me, ackee::RagdollMode::Dynamic, 0.12f);
            set_animation_parameter(me, "moving", false);
            phase = 1;
            elapsed_seconds = 0.0f;
            knockdowns = knockdowns + 1;
        }

        if (phase == 1 && elapsed_seconds >= down_seconds) {
            ragdoll_get_up(me, get_up_seconds);
            set_animation_parameter(me, "getting_up", true);
            phase = 2;
            elapsed_seconds = 0.0f;
        } else if (phase == 2) {
            // One step in the state is enough to take the transition; holding it would keep
            // her there for as long as the knockdown lasted.
            if (elapsed_seconds >= 0.2f) {
                set_animation_parameter(me, "getting_up", false);
            }
            if (elapsed_seconds >= get_up_seconds + portrait::get_up_clip_seconds) {
                phase = 0;
                elapsed_seconds = 0.0f;
                get_ups = get_ups + 1;
            }
        }

        set_global("down", phase != 0 ? 1.0 : 0.0);
        set_global("knockdowns", static_cast<double>(knockdowns.get()));
        set_global("get_ups", static_cast<double>(get_ups.get()));
        const std::optional<std::string> state = animation_state(me, "Body");
        set_global("state", portrait::hashed(state.value_or("None")));
    }
};
ACKEE_REGISTER(Knockdown);
