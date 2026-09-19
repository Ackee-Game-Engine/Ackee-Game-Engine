// Walks Ada off the flagstones and up the lawn with her feet on it. Same behaviour as Stroll in
// samples/portrait_rust/src/lib.rs.
#include "portrait.hpp"

class Stroll : public ackee::Component {
    ACKEE_COMPONENT(Stroll)
public:
    ACKEE_PROPERTY(float, speed) = portrait::stroll_speed;
    /// Where the walk stops, in metres along Z.
    ACKEE_PROPERTY(float, stop_at) = portrait::stroll_end;
    ACKEE_PROPERTY(bool, walking) = false;
    /// Footsteps heard since the scene opened.
    ACKEE_PROPERTY(std::uint32_t, steps) = 0;
    ACKEE_PROPERTY(bool, planted) = false;

    void on_tick(float dt) override {
        const ackee::Entity me = entity();
        if (!planted) {
            planted = true;
            set_foot_placement(me, true);
        }
        if (action_pressed("Stroll")) {
            walking = !walking.get();
        }

        // Every notify the graph fired in its last evaluation, offered once.
        if (animation_event_fired(me, "Footstep")) {
            steps = steps + 1;
        }

        const bool down = global("down") > 0.5;
        ackee::Transform transform = get_transform();
        if (walking && transform.translation.z <= stop_at) {
            walking = false;
        }
        const bool moving = walking && !down;
        if (moving) {
            transform.translation.z -= speed * dt;
        }
        if (!down) {
            // The ground she stands on, read out of the heightfield rather than off a
            // collider: the same number in a windowed run and a headless one.
            if (const auto ground = terrain_height_at(transform.translation.x, transform.translation.z)) {
                transform.translation.y = *ground;
            }
            set_transform(transform);
        }

        const float moving_speed = moving ? speed.get() : 0.0f;
        set_animation_parameter(me, "speed", moving_speed);
        set_animation_parameter(me, "moving", moving);
        set_global("speed", static_cast<double>(moving_speed));
        set_global("steps", static_cast<double>(steps.get()));
    }
};
ACKEE_REGISTER(Stroll);
