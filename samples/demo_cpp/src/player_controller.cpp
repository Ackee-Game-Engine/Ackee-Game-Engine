// Walks relative to the camera, jumps, and respawns after falling off the level.
// Same behaviour as PlayerController in samples/demo_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <cmath>

class PlayerController : public ackee::Component {
    ACKEE_COMPONENT(PlayerController)
public:
    ACKEE_PROPERTY(float, move_speed) = 5.0f;
    ACKEE_PROPERTY(float, jump_speed) = 7.0f;
    ACKEE_PROPERTY(float, gravity) = 20.0f;
    ACKEE_PROPERTY(float, vertical_velocity) = 0.0f;
    ACKEE_PROPERTY(bool, grounded) = false;
    ACKEE_PROPERTY(ackee::Vec3, spawn_point);
    ACKEE_PROPERTY(bool, initialized) = false;

    void on_begin_play() override {
        if (!initialized) {
            spawn_point = get_transform().translation;
            initialized = true;
        }
    }

    void on_tick(float dt) override {
        // Movement is relative to the camera's orbit angle (published by CameraFollow).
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
            play_sound("sounds/jump.wav", 0.6f);
        }

        const ackee::Vec3 desired = direction * (move_speed * dt) + ackee::Vec3{0.0f, vertical_velocity * dt, 0.0f};
        if (auto movement = move_character(desired, dt)) {
            grounded = movement->grounded;
            if (grounded && vertical_velocity < 0.0f) {
                vertical_velocity = -1.0f;
            }
        }

        if (direction.length() > 0.01f) {
            const float facing = std::atan2(-direction.x, -direction.z);
            transform()->rotation = ackee::Quat::from_rotation_y(facing);
        }

        // Animation: wave after winning, walk while moving on the ground, otherwise idle.
        if (global("won") > 0.5) {
            play_animation(entity(), "Wave", 0.3f, true);
        } else if (grounded && direction.length() > 0.1f) {
            play_animation(entity(), "Walk", 0.15f, true);
        } else {
            play_animation(entity(), "Idle", 0.25f, true);
        }

        if (get_transform().translation.y < -10.0f) {
            ackee::Transform respawn = get_transform();
            respawn.translation = spawn_point.get();
            set_transform(respawn);
            vertical_velocity = 0.0f;
            set_global("falls", global("falls") + 1.0);
        }
    }
};
ACKEE_REGISTER(PlayerController);
