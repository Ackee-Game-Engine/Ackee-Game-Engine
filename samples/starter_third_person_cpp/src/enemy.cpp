// The third-person action template (Phase 91a), in C++20: an enemy. The same as `Enemy` in
// samples/starter_third_person_rust, operation for operation.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <cmath>
#include <string_view>

/// Chases the hero when it is near enough to see, and bites it when it is in reach.
class Enemy : public ackee::Component {
    ACKEE_COMPONENT(Enemy)
public:
    ACKEE_PROPERTY(float, speed) = 2.6f;
    ACKEE_PROPERTY(float, sight) = 14.0f;
    ACKEE_PROPERTY(float, reach) = 1.5f;
    ACKEE_PROPERTY(float, bite_interval) = 1.2f;
    ACKEE_PROPERTY(float, cooldown) = 0.0f;

    void on_tick(float dt) override {
        const ackee::Entity me = entity();
        if (attribute(me, "health").value_or(0.0f) <= 0.0f) {
            add("kills", 1.0);
            play_sound("sounds/enemy_die.wav", 0.8f);
            const ackee::Vec3 at = get_transform().translation;
            spawn_prefab("effects/burst.ron", ackee::Transform::from_xyz(at.x, at.y, at.z));
            despawn(me);
            return;
        }
        cooldown = std::max(cooldown - dt, 0.0f);
        const auto hero = find_entity("Hero");
        if (!hero) {
            return;
        }
        const ackee::Vec3 target = get_transform(*hero).value_or(ackee::Transform{}).translation;
        const ackee::Vec3 at = get_transform().translation;
        const float dx = target.x - at.x;
        const float dz = target.z - at.z;
        const float distance = std::sqrt(dx * dx + dz * dz);
        const bool chasing = distance < sight && distance > reach;
        const float step = chasing ? speed * dt / distance : 0.0f;
        move_character({dx * step, -2.0f * dt, dz * step}, dt);
        if (distance > 0.01f) {
            transform()->rotation = ackee::Quat::from_rotation_y(std::atan2(-dx, -dz));
        }
        if (distance <= reach && cooldown <= 0.0f) {
            cooldown = bite_interval.get();
            apply_effect(*hero, "third_person/bite.effect.ron", false);
            add("bites", 1.0);
            play_sound("sounds/hurt.wav", 0.7f);
            play_animation(me, "Attack", 0.1f, false);
        } else if (chasing) {
            play_animation(me, "Run", 0.2f, true);
        } else if (cooldown <= 0.0f) {
            play_animation(me, "Idle", 0.3f, true);
        }
    }

private:
    void add(std::string_view name, double amount) { set_global(name, global(name) + amount); }
};
ACKEE_REGISTER(Enemy);
