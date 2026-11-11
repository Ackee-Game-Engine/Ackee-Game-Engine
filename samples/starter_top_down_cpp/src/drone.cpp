// The top-down template (Phase 91a), in C++20: a drone. The same as `Drone` in
// samples/starter_top_down_rust, operation for operation.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <string_view>

/// Homes in on the ranger and hurts it by touch.
class Drone : public ackee::Component {
    ACKEE_COMPONENT(Drone)
public:
    ACKEE_PROPERTY(float, speed) = 3.0f;
    ACKEE_PROPERTY(float, touch_interval) = 0.8f;
    ACKEE_PROPERTY(std::int32_t, points) = 10;
    ACKEE_PROPERTY(float, cooldown) = 0.0f;

    void on_tick(float dt) override {
        const ackee::Entity me = entity();
        if (attribute(me, "health").value_or(0.0f) <= 0.0f) {
            add("kills", 1.0);
            add("score", static_cast<double>(points.get()));
            add("alive", -1.0);
            play_sound("sounds/enemy_die.wav", 0.7f);
            const ackee::Vec3 at = get_transform().translation;
            spawn_prefab("effects/burst.ron", ackee::Transform::from_xyz(at.x, at.y, at.z));
            despawn(me);
            return;
        }
        cooldown = std::max(cooldown - dt, 0.0f);
        const auto ranger = find_entity("Ranger");
        if (!ranger) {
            return;
        }
        const ackee::Vec3 target = get_transform(*ranger).value_or(ackee::Transform{}).translation;
        const ackee::Vec3 at = get_transform().translation;
        const float dx = target.x - at.x;
        const float dz = target.z - at.z;
        const float distance = std::sqrt(dx * dx + dz * dz);
        const float step = distance > 0.9f ? speed * dt / distance : 0.0f;
        move_character({dx * step, -2.0f * dt, dz * step}, dt);
        if (distance > 0.01f) {
            transform()->rotation = ackee::Quat::from_rotation_y(std::atan2(-dx, -dz));
        }
        if (distance <= 1.1f && cooldown <= 0.0f && global("game_over") < 0.5) {
            cooldown = touch_interval.get();
            apply_effect(*ranger, "top_down/touch.effect.ron", false);
            add("hurts", 1.0);
            play_sound("sounds/hurt.wav", 0.7f);
        }
    }

private:
    void add(std::string_view name, double amount) { set_global(name, global(name) + amount); }
};
ACKEE_REGISTER(Drone);
