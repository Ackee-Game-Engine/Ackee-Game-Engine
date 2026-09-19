// Keeps Ada's head and eyes on the lens, within the limits her rig sets. Same behaviour as
// LookAt in samples/portrait_rust/src/lib.rs.
#include "portrait.hpp"

class LookAt : public ackee::Component {
    ACKEE_COMPONENT(LookAt)
public:
    /// How much of the way to the lens the chains go when the look is fully on.
    ACKEE_PROPERTY(float, weight) = 0.85f;
    /// How fast the weight eases, in units a second.
    ACKEE_PROPERTY(float, speed) = 1.4f;
    /// Where the ease is now, 0 to 1.
    ACKEE_PROPERTY(float, at) = 0.0f;

    void on_tick(float dt) override {
        const ackee::Entity me = entity();
        const bool down = global("down") > 0.5;
        const float wanted = down ? 0.0f : 1.0f;
        const float step = speed * dt;
        at = std::clamp(at + std::clamp(wanted - at, -step, step), 0.0f, 1.0f);
        const float amount = weight * portrait::eased(at);
        set_global("look", static_cast<double>(amount));

        if (amount <= 0.0f) {
            for (const char* chain : {"head", "left_eye", "right_eye"}) {
                clear_look_at(me, chain);
            }
            return;
        }
        const auto lens = find_entity(portrait::camera_name);
        if (!lens) {
            return;
        }
        const auto transform = get_transform(*lens);
        if (!transform) {
            return;
        }
        const ackee::Vec3 target = transform->translation;
        // The head takes most of the turn and the eyes finish it, which is what the rig's own
        // limits work out: the chains share the angle and each stops where its limit is.
        look_at(me, "head", target, amount);
        look_at(me, "left_eye", target, amount);
        look_at(me, "right_eye", target, amount);
    }
};
ACKEE_REGISTER(LookAt);
