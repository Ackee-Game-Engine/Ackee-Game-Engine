// The camera, circling the hall so that over a run every wall, both mirrors and the sphere come
// past. It turns with the elapsed time rather than by accumulating, so a replay puts the camera
// in the same place every run. Same behaviour as Orbit in samples/showroom_rust/src/lib.rs.
#include <ackee/ackee.hpp>

#include <cmath>
#include <numbers>

class Orbit : public ackee::Component {
    ACKEE_COMPONENT(Orbit)
public:
    ACKEE_PROPERTY(float, radius) = 11.0f;
    ACKEE_PROPERTY(float, height) = 2.6f;
    ACKEE_PROPERTY(float, start_degrees) = 0.0f;
    ACKEE_PROPERTY(float, degrees_per_second) = 9.0f;
    // How high up the middle of the hall the camera looks.
    ACKEE_PROPERTY(float, look_height) = 1.4f;

    void on_tick(float) override {
        const float degrees = start_degrees + static_cast<float>(elapsed()) * degrees_per_second;
        const float angle = degrees * (std::numbers::pi_v<float> / 180.0f);
        const ackee::Vec3 focus{0.0f, look_height.get(), 0.0f};
        ackee::Transform camera = get_transform();
        camera.translation =
            ackee::Vec3{std::sin(angle) * radius.get(), height.get(), std::cos(angle) * radius.get()};
        set_transform(camera.looking_at(focus, ackee::Vec3::up()));
    }
};
ACKEE_REGISTER(Orbit);
