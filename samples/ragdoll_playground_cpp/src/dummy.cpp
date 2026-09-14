// A powered ragdoll that takes hits, falls when knocked, and gets back up.
// Same behaviour as Dummy in samples/ragdoll_playground_rust/src/lib.rs.
#include <ackee/ackee.hpp>

class Dummy : public ackee::Component {
    ACKEE_COMPONENT(Dummy)
public:
    ACKEE_PROPERTY(float, recover_after) = 2.5f;
    ACKEE_PROPERTY(float, reaction_seconds) = 0.6f;
    ACKEE_PROPERTY(float, down_seconds) = 0.0f;
    ACKEE_PROPERTY(float, reaction_elapsed) = 0.0f;

    void on_tick(float dt) override {
        const ackee::Entity me = entity();
        const auto state = ragdoll_state(me);
        if (!state) {
            return;
        }
        if (action_pressed("Knock")) {
            ragdoll_set_mode(me, ackee::RagdollMode::Dynamic, 0.15f);
            down_seconds = 0.0f;
            set_global("knockdowns", global("knockdowns") + 1.0);
            return;
        }
        switch (state->mode) {
        case ackee::RagdollMode::Dynamic:
            down_seconds += dt;
            if (action_pressed("GetUp") || down_seconds >= recover_after) {
                ragdoll_get_up(me, 1.2f);
                set_global("got_up", global("got_up") + 1.0);
            }
            break;
        case ackee::RagdollMode::Partial:
            reaction_elapsed += dt;
            if (reaction_elapsed >= reaction_seconds) {
                reaction_elapsed = 0.0f;
                ragdoll_set_mode(me, ackee::RagdollMode::Powered, 0.3f);
            }
            break;
        case ackee::RagdollMode::Kinematic:
            // Back on its feet after a get-up: powered again, ready for the next hit.
            if (!state->getting_up) {
                ragdoll_set_mode(me, ackee::RagdollMode::Powered, 0.2f);
            }
            break;
        case ackee::RagdollMode::Powered:
            reaction_elapsed = 0.0f;
            break;
        }
    }
};
ACKEE_REGISTER(Dummy);
