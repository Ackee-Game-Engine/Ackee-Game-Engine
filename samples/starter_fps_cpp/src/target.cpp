// The first-person shooter template (Phase 91a), in C++20: a range target. The same as `Target`
// in samples/starter_fps_rust, operation for operation.
#include <ackee/ackee.hpp>

#include <cmath>
#include <cstdint>

/// A target that sways from side to side, goes down when its health runs out, scores, and
/// stands up again `respawn_seconds` later.
class Target : public ackee::Component {
    ACKEE_COMPONENT(Target)
public:
    ACKEE_PROPERTY(float, sway) = 0.0f;
    ACKEE_PROPERTY(float, sway_speed) = 1.0f;
    ACKEE_PROPERTY(std::int32_t, points) = 10;
    ACKEE_PROPERTY(float, respawn_seconds) = 3.0f;
    ACKEE_PROPERTY(ackee::Vec3, home) = ackee::Vec3{};
    ACKEE_PROPERTY(float, age) = 0.0f;
    ACKEE_PROPERTY(float, down) = 0.0f;
    ACKEE_PROPERTY(bool, initialized) = false;

    void on_tick(float dt) override {
        if (!initialized) {
            initialized = true;
            home = get_transform().translation;
        }
        const ackee::Entity me = entity();
        if (down > 0.0f) {
            down = down - dt;
            if (down <= 0.0f) {
                down = 0.0f;
                set_attribute_base(me, "health", 100.0f);
            }
        } else {
            age = age + dt;
            const float health = attribute(me, "health").value_or(0.0f);
            if (health <= 0.0f) {
                down = respawn_seconds.get();
                set_global("score", global("score") + static_cast<double>(points.get()));
                set_global("targets_down", global("targets_down") + 1.0);
                play_sound("sounds/break.wav", 0.8f);
                const ackee::Vec3 at = get_transform().translation;
                spawn_prefab("effects/dust.ron", ackee::Transform::from_xyz(at.x, at.y, at.z));
            }
        }
        const float sunk = down > 0.0f ? 1.6f : 0.0f;
        const ackee::Vec3 base = home;
        const float x = base.x + sway * std::sin(age * sway_speed);
        transform()->translation = ackee::Vec3{x, base.y - sunk, base.z};
    }
};
ACKEE_REGISTER(Target);
