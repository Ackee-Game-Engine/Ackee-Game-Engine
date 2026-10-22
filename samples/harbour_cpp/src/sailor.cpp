// Walks the quay and swims the harbour, pushing whatever floats in its way.
// Same behaviour as Sailor in samples/harbour_rust/src/lib.rs.
#include "harbour.hpp"

#include <cmath>

class Sailor : public ackee::Component {
    ACKEE_COMPONENT(Sailor)
public:
    ACKEE_PROPERTY(float, move_speed) = 6.0f;
    ACKEE_PROPERTY(float, jump_speed) = 6.5f;
    ACKEE_PROPERTY(float, gravity) = 20.0f;
    ACKEE_PROPERTY(float, vertical_velocity) = 0.0f;
    ACKEE_PROPERTY(bool, grounded) = false;

    void on_tick(float dt) override {
        // Movement is relative to the camera's orbit angle (published by HarbourCamera).
        const float yaw = static_cast<float>(global("camera_yaw"));
        const ackee::Vec3 forward{-std::sin(yaw), 0.0f, -std::cos(yaw)};
        const ackee::Vec3 right{std::cos(yaw), 0.0f, -std::sin(yaw)};
        ackee::Vec3 direction = forward * axis("MoveForward") + right * axis("MoveRight");
        if (direction.length() > 1.0f) {
            direction = direction.normalized();
        }

        const bool swimming = in_water(entity());
        if (swimming) {
            // The water holds the sailor up: no fall builds while swimming.
            vertical_velocity = 0.0f;
            grounded = false;
        } else {
            vertical_velocity -= gravity * dt;
            if (grounded && action_pressed("Jump")) {
                vertical_velocity = jump_speed.get();
            }
        }

        const ackee::Vec3 desired =
            direction * (move_speed * dt) + ackee::Vec3{0.0f, vertical_velocity * dt, 0.0f};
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

        set_global("swimming", swimming ? 1.0 : 0.0);
        if (swimming && direction.length() > 0.01f) {
            set_global("strokes", global("strokes") + 1.0);
        }
    }
};
ACKEE_REGISTER(Sailor);
