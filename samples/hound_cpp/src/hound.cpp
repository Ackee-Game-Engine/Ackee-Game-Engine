// Phase 45 behaviour sample in C++20: a hound in a mill yard, and the player it hunts. The
// same components as samples/hound_rust, number for number; what the hound decides is its
// behaviour graph (hound_assets/ai/hound.behaviour.ron), the same for both.

#include <ackee/ackee.hpp>

#include <algorithm>
#include <cstdint>

namespace {

// Metres a second walking, and sprinting.
constexpr float walk = 4.0f;
constexpr float sprint_speed = 7.0f;
// Seconds between a sprint's footfalls, each a noise this many metres loud.
constexpr float footfall_every = 0.4f;
constexpr float footfall_loudness = 14.0f;
// Health a bite takes.
constexpr double bite = 25.0;
// Where the player starts, and comes back to when the hound has had it.
constexpr ackee::Vec3 start{0.0f, 1.0f, 13.0f};

} // namespace

/// Walks and sprints by the move axes; a sprint is heard.
class Player : public ackee::Component {
    ACKEE_COMPONENT(Player)
public:
    ACKEE_PROPERTY(float, footfall) = 0.0f;

    void on_fixed_tick(float step) override {
        if (global("health") <= 0.0) {
            ackee::Transform transform = get_transform();
            transform.translation = start;
            set_transform(transform);
            set_global("health", 100.0);
            set_global("deaths", global("deaths") + 1.0);
            footfall = 0.0f;
            return;
        }
        const float forward = axis("MoveForward");
        const float right = axis("MoveRight");
        const bool sprint = action_down("Sprint");
        const ackee::Vec3 direction{right, 0.0f, -forward};
        const float length = direction.length();
        if (length <= 0.0f) {
            footfall = 0.0f;
            return;
        }
        const float speed = sprint ? sprint_speed : walk;
        const ackee::Vec3 desired = direction * (speed * step / std::max(length, 1.0f));
        move_character(desired, step);
        if (!sprint) {
            footfall = 0.0f;
            return;
        }
        footfall = footfall - step;
        if (footfall <= 0.0f) {
            report_noise(get_transform().translation, footfall_loudness, entity());
            footfall = footfall_every;
        }
    }
};
ACKEE_REGISTER(Player);

/// Plays the hound's `bite` task, and writes down where the hound is and what it hunts for the
/// parity run.
class Hound : public ackee::Component {
    ACKEE_COMPONENT(Hound)
public:
    ACKEE_PROPERTY(std::int32_t, bites) = 0;

    void on_fixed_tick(float) override {
        const ackee::Entity me = entity();
        if (behaviour_task(me) == "bite") {
            bites = bites + 1;
            set_global("bites", static_cast<double>(bites));
            set_global("health", global("health") - bite);
            finish_behaviour_task(me, "bite", true);
        }
        const ackee::Vec3 at = get_transform().translation;
        set_global("hound_x", static_cast<double>(at.x));
        set_global("hound_z", static_cast<double>(at.z));
        set_global("hound_hunting", blackboard_entity(me, "target").has_value() ? 1.0 : 0.0);
        set_global("hound_curious", blackboard_is_set(me, "last_sensed") ? 1.0 : 0.0);
    }
};
ACKEE_REGISTER(Hound);
