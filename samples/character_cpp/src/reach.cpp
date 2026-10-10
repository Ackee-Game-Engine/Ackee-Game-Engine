// The figure reaches its right hand out in front of it and back again, carried by full-body
// IK. Same behaviour as Reach in samples/character_rust/src/lib.rs.
#include "studio.hpp"

#include <algorithm>

class Reach : public ackee::Component {
    ACKEE_COMPONENT(Reach)
public:
    ACKEE_PROPERTY(float, start_at) = studio::reach_start;
    ACKEE_PROPERTY(float, ease) = studio::reach_ease;
    ACKEE_PROPERTY(float, hold) = studio::reach_hold;
    /// How far in the reach is, 0 to 1.
    ACKEE_PROPERTY(float, weight) = 0.0f;

    void on_tick(float) override {
        const ackee::Entity me = entity();
        const float t = static_cast<float>(elapsed()) - start_at;
        const float span = std::max(ease.get(), 1e-3f);
        const float rise = t / span;
        const float fall = (2.0f * span + hold - t) / span;
        const float was = weight;
        weight = studio::eased(std::min(rise, fall));
        set_global("reach", static_cast<double>(weight.get()));
        if (weight <= 0.0f) {
            if (was > 0.0f) {
                for (const char* effector : {"right_hand", "left_foot", "right_foot"}) {
                    clear_effector(me, effector);
                }
            }
            return;
        }
        const ackee::Vec3 at = get_transform().translation;
        const ackee::Vec3 target{
            at.x + studio::reach_offset.x,
            at.y + studio::reach_offset.y,
            at.z + studio::reach_offset.z,
        };
        set_effector(me, "right_hand", target, std::nullopt, weight);
        pin_effector(me, "left_foot", weight);
        pin_effector(me, "right_foot", weight);
        if (const auto miss = effector_error(me, "right_hand")) {
            set_global("reach_miss", static_cast<double>(*miss));
        }
    }
};
ACKEE_REGISTER(Reach);
