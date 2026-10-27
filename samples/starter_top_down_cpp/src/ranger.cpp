// The top-down template (Phase 91a), in C++20: the ranger. The same as `Ranger` in
// samples/starter_top_down_rust, operation for operation.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <cmath>
#include <string_view>

/// Moves with WASD or the left stick; aims with the arrow keys or the right stick and fires
/// while aiming, or fires the way it faces with the button.
class Ranger : public ackee::Component {
    ACKEE_COMPONENT(Ranger)
public:
    ACKEE_PROPERTY(float, move_speed) = 6.0f;
    ACKEE_PROPERTY(float, fire_interval) = 0.18f;
    ACKEE_PROPERTY(float, aim_x) = 0.0f;
    ACKEE_PROPERTY(float, aim_z) = -1.0f;
    ACKEE_PROPERTY(float, cooldown) = 0.0f;

    void on_tick(float dt) override {
        if (global("game_over") > 0.5) {
            return;
        }
        // Move on the ground, at most at full speed on a diagonal.
        float x = axis("MoveRight");
        float z = -axis("MoveForward");
        const float length = std::sqrt(x * x + z * z);
        if (length > 1.0f) {
            x /= length;
            z /= length;
        }
        const float stride = move_speed * dt;
        move_character({x * stride, -2.0f * dt, z * stride}, dt);
        play_animation(entity(), length > 0.1f ? "Run" : "Idle", 0.2f, true);

        // Aim where the right hand points; with nothing there, where it walks.
        const float ax = axis("AimRight");
        const float az = -axis("AimForward");
        const float aim = std::sqrt(ax * ax + az * az);
        if (aim > 0.3f) {
            aim_x = ax / aim;
            aim_z = az / aim;
        } else if (length > 0.1f) {
            aim_x = x / length;
            aim_z = z / length;
        }
        transform()->rotation = ackee::Quat::from_rotation_y(std::atan2(-aim_x.get(), -aim_z.get()));
        set_global("aim_x", static_cast<double>(aim_x.get()));
        set_global("aim_z", static_cast<double>(aim_z.get()));

        // Fire while aiming, or while the button is held.
        cooldown = std::max(cooldown - dt, 0.0f);
        if ((aim > 0.3f || action_down("Fire")) && cooldown <= 0.0f) {
            cooldown = fire_interval.get();
            const ackee::Vec3 at = get_transform().translation;
            const ackee::Vec3 muzzle{at.x + aim_x * 0.8f, at.y + 0.2f, at.z + aim_z * 0.8f};
            spawn_prefab("top_down/bolt.ron", ackee::Transform::from_xyz(muzzle.x, muzzle.y, muzzle.z));
            add("shots", 1.0);
            play_sound("sounds/shoot.wav", 0.5f);
        }
    }

private:
    void add(std::string_view name, double amount) { set_global(name, global(name) + amount); }
};
ACKEE_REGISTER(Ranger);
