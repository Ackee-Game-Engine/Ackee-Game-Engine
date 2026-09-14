// Circles the camera around `center` at `radius` and `height`, looking at the center. Same
// behaviour as CameraOrbit in samples/lights_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <cmath>
#include <numbers>

class CameraOrbit : public ackee::Component {
    ACKEE_COMPONENT(CameraOrbit)
public:
    ACKEE_PROPERTY(ackee::Vec3, center) = ackee::Vec3{0.0f, 1.5f, 0.0f};
    ACKEE_PROPERTY(float, radius) = 14.0f;
    ACKEE_PROPERTY(float, height) = 6.0f;
    ACKEE_PROPERTY(float, degrees_per_second) = 6.0f;
    ACKEE_PROPERTY(float, start_degrees) = 30.0f;

    void on_tick(float) override {
        const float degrees = start_degrees + static_cast<float>(elapsed()) * degrees_per_second;
        const float angle = degrees * (std::numbers::pi_v<float> / 180.0f);
        const ackee::Vec3 focus = center.get();
        const ackee::Vec3 position =
            focus + ackee::Vec3{std::sin(angle) * radius.get(), height.get(), std::cos(angle) * radius.get()};
        ackee::Transform camera = get_transform();
        camera.translation = position;
        set_transform(camera.looking_at(focus, ackee::Vec3::up()));
    }
};
ACKEE_REGISTER(CameraOrbit);
