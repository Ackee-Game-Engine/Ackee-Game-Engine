// Spins and bobs; adds to the score and disappears when the player touches it.
// Same behaviour as Pickup in samples/demo_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <cmath>
#include <numbers>

class Pickup : public ackee::Component {
    ACKEE_COMPONENT(Pickup)
public:
    ACKEE_PROPERTY(float, value) = 1.0f;
    ACKEE_PROPERTY(float, spin_degrees_per_second) = 120.0f;
    ACKEE_PROPERTY(float, bob_height) = 0.2f;
    ACKEE_PROPERTY(float, bob_speed) = 3.0f;
    ACKEE_PROPERTY(float, base_height) = 0.0f;
    ACKEE_PROPERTY(float, age) = 0.0f;
    ACKEE_PROPERTY(bool, initialized) = false;

    void on_tick(float dt) override {
        if (!initialized) {
            base_height = get_transform().translation.y;
            initialized = true;
        }
        age += dt;
        {
            auto t = transform();
            t->rotation = ackee::Quat::from_rotation_y(spin_degrees_per_second * age * (std::numbers::pi_v<float> / 180.0f));
            t->translation.y = base_height + bob_height * std::sin(age * bob_speed);
        }

        for (const ackee::Entity other : overlaps()) {
            if (entity_name(other) == "Player") {
                set_global("score", global("score") + static_cast<double>(value.get()));
                play_sound("sounds/pickup.wav", 0.8f);
                // A short, light buzz on a pad; nothing on a keyboard, in a replay or headless.
                rumble(0.25f, 0.6f, 0.12f);
                spawn_prefab("prefabs/sparkle.ron", ackee::Transform::from_translation(get_transform().translation));
                despawn(entity());
                break;
            }
        }
    }
};
ACKEE_REGISTER(Pickup);
