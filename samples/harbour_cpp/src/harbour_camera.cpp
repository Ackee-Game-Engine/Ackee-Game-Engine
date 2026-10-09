// Follows the sailor at a distance, staying above the quay and the waves.
// Same behaviour as HarbourCamera in samples/harbour_rust/src/lib.rs.
#include "harbour.hpp"

#include <algorithm>
#include <cmath>

class HarbourCamera : public ackee::Component {
    ACKEE_COMPONENT(HarbourCamera)
public:
    ACKEE_PROPERTY(float, distance) = 12.0f;
    ACKEE_PROPERTY(float, height) = 5.0f;
    ACKEE_PROPERTY(float, orbit_degrees_per_second) = 70.0f;
    ACKEE_PROPERTY(float, smoothing) = 5.0f;
    ACKEE_PROPERTY(float, yaw) = 0.0f;
    ACKEE_PROPERTY(bool, initialized) = false;

    void on_tick(float dt) override {
        const auto sailor = find_entity("Sailor");
        if (!sailor) {
            return;
        }
        const auto target = get_transform(*sailor);
        if (!target) {
            return;
        }
        yaw += axis("CameraOrbit") * (orbit_degrees_per_second * harbour::radians) * dt;

        const ackee::Vec3 focus = target->translation + ackee::Vec3{0.0f, 1.2f, 0.0f};
        const ackee::Vec3 desired = target->translation
            + ackee::Vec3{std::sin(yaw.get()) * distance, height.get(), std::cos(yaw.get()) * distance};
        const ackee::Vec3 current = get_transform().translation;
        ackee::Vec3 position = desired;
        if (initialized) {
            position = current + (desired - current) * std::min(smoothing * dt, 1.0f);
        } else {
            initialized = true;
        }
        // Keep the lens out of the waves.
        if (const auto sea = water_height_at(position)) {
            position.y = std::max(position.y, *sea + 1.5f);
        }

        ackee::Transform camera = get_transform();
        camera.translation = position;
        set_transform(camera.looking_at(focus, ackee::Vec3::up()));
        set_global("camera_yaw", static_cast<double>(yaw.get()));
    }
};
ACKEE_REGISTER(HarbourCamera);
