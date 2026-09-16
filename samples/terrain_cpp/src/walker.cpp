// Walks the island, jumps, and plays a footstep for the ground it is on.
// Same behaviour as Walker in samples/terrain_rust/src/lib.rs.
#include "island.hpp"

#include <cmath>
#include <string>

class Walker : public ackee::Component {
    ACKEE_COMPONENT(Walker)
public:
    ACKEE_PROPERTY(float, move_speed) = 6.0f;
    ACKEE_PROPERTY(float, jump_speed) = 6.5f;
    ACKEE_PROPERTY(float, gravity) = 20.0f;
    ACKEE_PROPERTY(float, vertical_velocity) = 0.0f;
    ACKEE_PROPERTY(bool, grounded) = false;
    /// Meters walked since the last footstep.
    ACKEE_PROPERTY(float, stride) = 0.0f;

    void on_tick(float dt) override {
        // Movement is relative to the camera's orbit angle (published by IslandCamera).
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
        if (grounded && stride >= island::stride) {
            stride = 0.0f;
            footstep(after);
        }

        // The ground the walker is on, for the heads-up display.
        if (auto layer = terrain_layer_at(after.x, after.z)) {
            set_global("surface", static_cast<double>(layer->index));
        }
        const bool moving = grounded && walked > 0.001f;
        play_animation(entity(), moving ? "Walk" : "Idle", 0.2f, true);
    }

private:
    /// One footstep, in the voice of the ground underfoot.
    void footstep(ackee::Vec3 at) {
        const auto layer = terrain_layer_at(at.x, at.z);
        // Off the terrain or on a tile that hasn't streamed in: no step to hear.
        if (!layer) {
            return;
        }
        // Dirt is the gravel of the higher slopes, so it steps like rock.
        std::string sound = "sounds/step_grass.wav";
        if (layer->name == "sand") {
            sound = "sounds/step_sand.wav";
        } else if (layer->name == "rock" || layer->name == "dirt") {
            sound = "sounds/step_rock.wav";
        }
        play_sound(sound, 0.7f);
        set_global("steps", global("steps") + 1.0);
    }
};
ACKEE_REGISTER(Walker);
