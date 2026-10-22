// Walks the valley, jumps, and notes the biome and the ferns around it every stride.
// Same behaviour as Walker in samples/highlands_rust/src/lib.rs.
#include "highlands.hpp"

#include <cmath>

class Walker : public ackee::Component {
    ACKEE_COMPONENT(Walker)
public:
    ACKEE_PROPERTY(float, move_speed) = 6.0f;
    ACKEE_PROPERTY(float, jump_speed) = 6.5f;
    ACKEE_PROPERTY(float, gravity) = 20.0f;
    ACKEE_PROPERTY(float, vertical_velocity) = 0.0f;
    ACKEE_PROPERTY(bool, grounded) = false;
    /// Metres walked since the last look.
    ACKEE_PROPERTY(float, stride) = 0.0f;

    void on_tick(float dt) override {
        // Movement is relative to the camera's orbit angle (published by HighlandsCamera).
        const float yaw = static_cast<float>(global("camera_yaw"));
        const ackee::Vec3 forward{-std::sin(yaw), 0.0f, -std::cos(yaw)};
        const ackee::Vec3 right{std::cos(yaw), 0.0f, -std::sin(yaw)};
        ackee::Vec3 direction = forward * axis("MoveForward") + right * axis("MoveRight");
        if (direction.length() > 1.0f) {
            direction = direction.normalized();
        }

        vertical_velocity -= gravity * dt;
        if (grounded && action_pressed("Jump")) {
            vertical_velocity = jump_speed.get();
        }

        const ackee::Vec3 before = get_transform().translation;
        const ackee::Vec3 desired =
            direction * (move_speed * dt) + ackee::Vec3{0.0f, vertical_velocity * dt, 0.0f};
        if (auto movement = move_character(desired, dt)) {
            grounded = movement->grounded;
            if (grounded && vertical_velocity < 0.0f) {
                // Keep a little push into the ground, so slopes don't bounce the character.
                vertical_velocity = -1.0f;
            }
        }
        const ackee::Vec3 after = get_transform().translation;

        if (direction.length() > 0.01f) {
            const float facing = std::atan2(-direction.x, -direction.z);
            transform()->rotation = ackee::Quat::from_rotation_y(facing);
        }

        const float walked = ackee::Vec3{after.x - before.x, 0.0f, after.z - before.z}.length();
        stride += walked;
        if (grounded && stride >= highlands::stride) {
            stride = 0.0f;
            look_around(after);
        }
        const bool moving = grounded && walked > 0.001f;
        play_animation(entity(), moving ? "Walk" : "Idle", 0.2f, true);
    }

private:
    /// The biome underfoot and the ferns within reach, into the globals the report records.
    void look_around(ackee::Vec3 at) {
        const auto biome = terrain_biome_at(at);
        set_global("biome", biome ? static_cast<double>(biome->index) : -1.0);
        const auto ferns = terrain_scatter_near("ferns", at, highlands::fern_reach);
        set_global("ferns", static_cast<double>(ferns.size()));
        set_global("steps", global("steps") + 1.0);
    }
};
ACKEE_REGISTER(Walker);
