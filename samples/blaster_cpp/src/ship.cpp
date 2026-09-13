// The player's ship: flies, fires lasers, and loses a life when an asteroid hits it.
// Same behaviour as Ship in samples/blaster_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <algorithm>

namespace {
constexpr float k_ship_half_width = 15.0f;
constexpr float k_ship_bottom = -8.0f;
constexpr float k_ship_top = 6.0f;
} // namespace

class Ship : public ackee::Component {
    ACKEE_COMPONENT(Ship)
public:
    ACKEE_PROPERTY(float, speed) = 10.0f;
    ACKEE_PROPERTY(float, fire_interval) = 0.18f;
    ACKEE_PROPERTY(float, cooldown) = 0.0f;
    ACKEE_PROPERTY(float, invulnerable) = 0.0f;

    void on_tick(float dt) override {
        if (global("game_over") > 0.5) {
            return;
        }
        const ackee::Entity me = entity();
        const ackee::Vec3 input{axis("MoveRight"), axis("MoveUp"), 0.0f};
        ackee::Transform t = get_transform();
        ackee::Vec3 position = t.translation + input * (speed * dt);
        position.x = std::clamp(position.x, -k_ship_half_width, k_ship_half_width);
        position.y = std::clamp(position.y, k_ship_bottom, k_ship_top);
        t.translation = position;
        set_transform(t);

        if (const auto exhaust = find_entity("Exhaust")) {
            set_transform(*exhaust, ackee::Transform::from_xyz(position.x, position.y - 0.8f, 0.0f));
        }
        if (input.y > 0.1f) {
            play_sprite(me, "Thrust");
        } else {
            set_sprite_frame(me, 0);
        }

        cooldown = std::max(cooldown - dt, 0.0f);
        if (action_down("Fire") && cooldown <= 0.0f) {
            cooldown = fire_interval.get();
            spawn_prefab("prefabs/laser.ron", ackee::Transform::from_xyz(position.x, position.y + 0.9f, 0.0f));
            play_sound("sounds/laser.wav", 0.35f);
        }

        if (invulnerable > 0.0f) {
            invulnerable = std::max(invulnerable - dt, 0.0f);
            const bool blink = static_cast<int>(invulnerable * 10.0f) % 2 == 1;
            set_sprite_color(me, ackee::Color::rgba(1.0f, 1.0f, 1.0f, blink ? 0.25f : 1.0f));
            return;
        }
        for (const ackee::Entity other : overlaps()) {
            if (entity_name(other) != "Asteroid") {
                continue;
            }
            despawn(other);
            spawn_prefab("prefabs/explosion.ron", ackee::Transform::from_xyz(position.x, position.y, 0.0f));
            play_sound("sounds/hit.wav", 0.7f);
            const double lives = global("lives") - 1.0;
            set_global("lives", lives);
            if (lives <= 0.0) {
                set_global("game_over", 1.0);
                set_transform(ackee::Transform::from_xyz(0.0f, -40.0f, 0.0f));
                if (const auto exhaust = find_entity("Exhaust")) {
                    set_particles_emitting(*exhaust, false);
                }
            } else {
                invulnerable = 2.0f;
            }
            break;
        }
    }
};
ACKEE_REGISTER(Ship);
