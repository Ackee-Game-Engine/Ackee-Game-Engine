// Follows the walker at a distance, staying above the ground.
// Same behaviour as HighlandsCamera in samples/highlands_rust/src/lib.rs.
#include "highlands.hpp"

#include <algorithm>
#include <cmath>

class HighlandsCamera : public ackee::Component {
    ACKEE_COMPONENT(HighlandsCamera)
public:
    ACKEE_PROPERTY(float, distance) = 12.0f;
    ACKEE_PROPERTY(float, height) = 5.0f;
    ACKEE_PROPERTY(float, orbit_degrees_per_second) = 70.0f;
    ACKEE_PROPERTY(float, smoothing) = 5.0f;
    ACKEE_PROPERTY(float, yaw) = 0.0f;
    ACKEE_PROPERTY(bool, initialized) = false;

    void on_tick(float dt) override {
        const auto walker = find_entity("Walker");
        if (!walker) {
            return;
        }
        const auto target = get_transform(*walker);
        if (!target) {
            return;
        }
        yaw += axis("CameraOrbit") * (orbit_degrees_per_second * highlands::radians) * dt;

        const ackee::Vec3 focus = target->translation + ackee::Vec3{0.0f, 1.6f, 0.0f};
        const ackee::Vec3 desired = target->translation
            + ackee::Vec3{std::sin(yaw.get()) * distance, height.get(), std::cos(yaw.get()) * distance};
        const ackee::Vec3 current = get_transform().translation;
        ackee::Vec3 position = desired;
        if (initialized) {
            position = current + (desired - current) * std::min(smoothing * dt, 1.0f);
        } else {
            initialized = true;
        }
        // Don't let a hill come between the camera and the walker.
        if (const auto ground = terrain_height_at(position.x, position.z)) {
            position.y = std::max(position.y, *ground + 2.0f);
        }

        ackee::Transform camera = get_transform();
        camera.translation = position;
        set_transform(camera.looking_at(focus, ackee::Vec3::up()));
        set_global("camera_yaw", static_cast<double>(yaw.get()));
    }
};
ACKEE_REGISTER(HighlandsCamera);
