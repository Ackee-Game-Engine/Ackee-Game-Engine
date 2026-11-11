// The co-op survival template (Phase 91a), in C++20: a survivor, one player. The same as
// `Survivor` in samples/starter_survival_rust, operation for operation.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <format>
#include <string_view>

/// One player: walks, chops wood, puts it on the fire, and strikes shades.
class Survivor : public ackee::Component {
    ACKEE_COMPONENT(Survivor)
public:
    ACKEE_PROPERTY(std::int32_t, player) = -1;
    ACKEE_PROPERTY(float, move_speed) = 5.0f;
    ACKEE_PROPERTY(float, action_interval) = 0.5f;
    ACKEE_PROPERTY(std::int32_t, wood_max) = 4;
    ACKEE_PROPERTY(std::int32_t, wood) = 0;
    ACKEE_PROPERTY(float, face_x) = 0.0f;
    ACKEE_PROPERTY(float, face_z) = -1.0f;
    ACKEE_PROPERTY(float, cooldown) = 0.0f;

    void on_tick(float dt) override {
        const std::int32_t who = whom();
        const std::int32_t index = std::max(player.get(), 0);
        const bool over = global("fire_out") > 0.5 || global("won") > 0.5;

        // Walk on the ground, at most at full speed on a diagonal, facing the way it walks.
        float x = axis_of(who, "MoveRight");
        float z = -axis_of(who, "MoveForward");
        const float length = std::sqrt(x * x + z * z);
        if (length > 1.0f) {
            x /= length;
            z /= length;
        }
        const float stride = move_speed * dt;
        move_character({x * stride, -2.0f * dt, z * stride}, dt);
        play_animation(entity(), length > 0.1f ? "Run" : "Idle", 0.2f, true);
        if (length > 0.1f) {
            face_x = x / length;
            face_z = z / length;
            transform()->rotation = ackee::Quat::from_rotation_y(std::atan2(-face_x.get(), -face_z.get()));
        }

        cooldown = std::max(cooldown - dt, 0.0f);
        const ackee::Vec3 at = get_transform().translation;
        if (!over && cooldown <= 0.0f && pressed(who, "Interact")) {
            cooldown = action_interval.get();
            const auto fire = find_entity("Campfire");
            const ackee::Vec3 fire_at =
                fire ? get_transform(*fire).value_or(ackee::Transform{}).translation : ackee::Vec3{};
            const float fx = fire_at.x - at.x;
            const float fz = fire_at.z - at.z;
            const bool near_fire = fire.has_value() && fx * fx + fz * fz <= 9.0f;
            if (near_fire && wood > 0) {
                // A log on the fire.
                wood = wood - 1;
                apply_effect(*fire, "survival/log.effect.ron", false);
                add("logs", 1.0);
                play_sound("sounds/pickup.wav", 0.6f);
            } else if (wood < wood_max) {
                // An axe blow at the first tree in reach.
                bool chopped = false;
                for (const ackee::Entity other : overlap_sphere(at, 1.6f, ackee::LayerMask::all())) {
                    if (!chopped && has_tag(other, "Tree")) {
                        chopped = true;
                        apply_effect(other, "survival/chop.effect.ron", false);
                    }
                }
                if (chopped) {
                    wood = wood + 1;
                    add("chops", 1.0);
                    play_sound("sounds/hit.wav", 0.7f);
                }
            }
        }
        if (!over && cooldown <= 0.0f && pressed(who, "Attack")) {
            // A blow with a burning brand at everything dark in front.
            cooldown = action_interval.get();
            play_sound("sounds/swing.wav", 0.6f);
            const ackee::Vec3 centre{at.x + face_x * 1.0f, at.y, at.z + face_z * 1.0f};
            for (const ackee::Entity other : overlap_sphere(centre, 1.3f, ackee::LayerMask::all())) {
                if (has_tag(other, "Enemy")) {
                    apply_effect(other, "survival/strike.effect.ron", false);
                    add("hits", 1.0);
                }
            }
        }
        set_global(std::format("wood_{}", index), static_cast<double>(wood.get()));
    }

private:
    void add(std::string_view name, double amount) { set_global(name, global(name) + amount); }

    // Who this survivor answers to: its own player; or, with two at the fire, the first
    // survivor is player 0; alone, every device together.
    [[nodiscard]] std::int32_t whom() const {
        if (player >= 0) {
            return player.get();
        }
        if (player_count() >= 2) {
            return 0;
        }
        return -1;
    }

    [[nodiscard]] float axis_of(std::int32_t who, std::string_view name) const {
        return who >= 0 ? player_axis(static_cast<std::uint32_t>(who), name) : axis(name);
    }

    [[nodiscard]] bool pressed(std::int32_t who, std::string_view name) const {
        return who >= 0 ? player_action_pressed(static_cast<std::uint32_t>(who), name) : action_pressed(name);
    }
};
ACKEE_REGISTER(Survivor);
