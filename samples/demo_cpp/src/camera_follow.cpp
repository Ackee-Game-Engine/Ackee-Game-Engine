// Orbits the player at a distance and height, smoothing its movement.
// Same behaviour as CameraFollow in samples/demo_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <cmath>
#include <numbers>

class CameraFollow : public ackee::Component {
    ACKEE_COMPONENT(CameraFollow)
public:
    ACKEE_PROPERTY(float, distance) = 8.0f;
    ACKEE_PROPERTY(float, height) = 4.0f;
    ACKEE_PROPERTY(float, orbit_degrees_per_second) = 90.0f;
    ACKEE_PROPERTY(float, smoothing) = 6.0f;
    ACKEE_PROPERTY(float, yaw) = 0.0f;
    ACKEE_PROPERTY(bool, initialized) = false;

    void on_tick(float dt) override {
        const auto player = find_entity("Player");
        if (!player) {
            return;
        }
        const auto target = get_transform(*player);
        if (!target) {
            return;
        }
        yaw += axis("CameraOrbit") * (orbit_degrees_per_second * (std::numbers::pi_v<float> / 180.0f)) * dt;

        const ackee::Vec3 focus = target->translation + ackee::Vec3{0.0f, 1.0f, 0.0f};
        const ackee::Vec3 desired =
            target->translation + ackee::Vec3{std::sin(yaw.get()) * distance, height.get(), std::cos(yaw.get()) * distance};
        const ackee::Vec3 current = get_transform().translation;
        ackee::Vec3 position = desired;
        if (initialized) {
            position = current + (desired - current) * std::min(smoothing * dt, 1.0f);
        } else {
            initialized = true;
        }
        ackee::Transform camera = get_transform();
        camera.translation = position;
        set_transform(camera.looking_at(focus, ackee::Vec3::up()));
        set_global("camera_yaw", static_cast<double>(yaw.get()));
    }
};
ACKEE_REGISTER(CameraFollow);
