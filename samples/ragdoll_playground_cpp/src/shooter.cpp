// Aims from the camera and shoots balls, putting hit dummies into a partial ragdoll.
// Same behaviour as Shooter in samples/ragdoll_playground_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <cmath>

namespace {

constexpr float DEG = 3.14159265358979323846f / 180.0f;

// The world direction for a yaw (left of -Z) and a pitch (above the horizon), in degrees.
// Sines and cosines rather than quaternion rotation, so C++ and Rust compute the same bits.
ackee::Vec3 aim_direction(float yaw_degrees, float pitch_degrees) {
    const float yaw = yaw_degrees * DEG;
    const float pitch = pitch_degrees * DEG;
    return {-std::sin(yaw) * std::cos(pitch), std::sin(pitch), -std::cos(yaw) * std::cos(pitch)};
}

} // namespace

class Shooter : public ackee::Component {
    ACKEE_COMPONENT(Shooter)
public:
    ACKEE_PROPERTY(float, yaw_degrees) = 0.0f;
    ACKEE_PROPERTY(float, pitch_degrees) = -12.0f;
    ACKEE_PROPERTY(float, aim_speed) = 45.0f;
    ACKEE_PROPERTY(float, ball_speed) = 25.0f;
    ACKEE_PROPERTY(float, impulse) = 12.0f;
    ACKEE_PROPERTY(ackee::Entity, pending_ball);
    ACKEE_PROPERTY(ackee::Vec3, pending_velocity);

    void on_tick(float dt) override {
        yaw_degrees -= axis("AimX") * aim_speed * dt;
        pitch_degrees = std::clamp(pitch_degrees + axis("AimY") * aim_speed * dt, -40.0f, 30.0f);

        if (is_alive(pending_ball)) {
            set_velocity(pending_ball, pending_velocity);
            pending_ball = ackee::Entity{};
        }

        if (action_pressed("Fire")) {
            const ackee::Vec3 origin = get_transform().translation;
            const ackee::Vec3 direction = aim_direction(yaw_degrees, pitch_degrees);
            ackee::Transform spawn;
            spawn.translation = origin + direction * 1.5f;
            pending_ball = spawn_prefab("prefabs/ball.ron", spawn);
            pending_velocity = direction * ball_speed;
            set_global("shots", global("shots") + 1.0);

            // A shot that would land on a ragdoll bone reacts at once: that part of the body
            // goes loose and takes the hit.
            if (const auto shot = raycast_bone(origin, direction, 100.0f); shot && shot->bone) {
                const ackee::Entity target = shot->hit.entity;
                ragdoll_set_mode(target, ackee::RagdollMode::Partial, 0.1f, "spine");
                ragdoll_apply_impulse(target, *shot->bone, direction * impulse, shot->hit.point);
                set_global("hits", global("hits") + 1.0);
            }
        }
    }
};
ACKEE_REGISTER(Shooter);
