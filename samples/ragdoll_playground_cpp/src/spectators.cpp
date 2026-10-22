// A crowd of robots drawn from vertex animation textures: `at` seconds in, every member starts
// waving, a tenth of a second after the one before, and the dusk post effect deepens. Same
// behaviour as Spectators in samples/ragdoll_playground_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <cmath>

class Spectators : public ackee::Component {
    ACKEE_COMPONENT(Spectators)
public:
    ACKEE_PROPERTY(float, at) = 3.0f;
    ACKEE_PROPERTY(float, dusk) = 0.6f;
    ACKEE_PROPERTY(float, elapsed) = 0.0f;
    ACKEE_PROPERTY(bool, cheered) = false;

    void on_tick(float dt) override {
        elapsed = elapsed.get() + dt;
        const ackee::Entity me = entity();
        const std::uint32_t members = crowd_member_count(me);
        set_global("crowd_members", static_cast<double>(members));
        if (!cheered.get() && elapsed.get() >= at.get()) {
            cheered = true;
            for (std::uint32_t member = 0; member < members; ++member) {
                play_crowd_clip(me, member, "Wave", static_cast<float>(member) * 0.1f, 1.0f);
            }
            set_post_effect_parameter("dusk", "strength", {dusk.get(), 0.0f, 0.0f, 0.0f});
        }
        if (const auto strength = post_effect_parameter("dusk", "strength")) {
            set_global("dusk", static_cast<double>(std::round((*strength)[0] * 100.0f)));
        }
    }
};
ACKEE_REGISTER(Spectators);
