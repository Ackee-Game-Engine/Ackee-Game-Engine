// The co-op survival template (Phase 91a), in C++20: a shade. The same as `Shade` in
// samples/starter_survival_rust, operation for operation.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <cmath>
#include <string_view>

/// Goes for the fire and drains its fuel until it is driven off.
class Shade : public ackee::Component {
    ACKEE_COMPONENT(Shade)
public:
    ACKEE_PROPERTY(float, speed) = 1.8f;
    ACKEE_PROPERTY(float, drain_interval) = 1.0f;
    ACKEE_PROPERTY(float, cooldown) = 0.0f;

    void on_tick(float dt) override {
        const ackee::Entity me = entity();
        if (attribute(me, "health").value_or(0.0f) <= 0.0f) {
            add("kills", 1.0);
            play_sound("sounds/enemy_die.wav", 0.7f);
            const ackee::Vec3 at = get_transform().translation;
            spawn_prefab("effects/burst.ron", ackee::Transform::from_xyz(at.x, at.y, at.z));
            despawn(me);
            return;
        }
        cooldown = std::max(cooldown - dt, 0.0f);
        const auto fire = find_entity("Campfire");
        if (!fire) {
            return;
        }
        const ackee::Vec3 target = get_transform(*fire).value_or(ackee::Transform{}).translation;
        const ackee::Vec3 at = get_transform().translation;
        const float dx = target.x - at.x;
        const float dz = target.z - at.z;
        const float distance = std::sqrt(dx * dx + dz * dz);
        const float step = distance > 2.0f ? speed * dt / distance : 0.0f;
        move_character({dx * step, -2.0f * dt, dz * step}, dt);
        play_animation(me, step > 0.0f ? "Run" : "Attack", 0.2f, true);
        if (distance > 0.01f) {
            transform()->rotation = ackee::Quat::from_rotation_y(std::atan2(-dx, -dz));
        }
        if (distance <= 2.2f && cooldown <= 0.0f && global("fire_out") < 0.5) {
            cooldown = drain_interval.get();
            apply_effect(*fire, "survival/drain.effect.ron", false);
            add("drains", 1.0);
        }
    }

private:
    void add(std::string_view name, double amount) { set_global(name, global(name) + amount); }
};
ACKEE_REGISTER(Shade);
