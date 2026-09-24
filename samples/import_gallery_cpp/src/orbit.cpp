// The camera: a slow sweep to and fro round the plinths, looking at their tops. Same behaviour
// as Orbit in samples/import_gallery_rust/src/lib.rs, operation for operation: the position is
// a sine and a cosine of the same angle, worked out in the same order, rather than a vector
// turned by a quaternion, so both languages put the camera on the same bits.
#include <ackee/ackee.hpp>

#include <algorithm>
#include <cmath>
#include <numbers>

class Orbit : public ackee::Component {
    ACKEE_COMPONENT(Orbit)
public:
    // The point on the floor the camera circles, in metres.
    ACKEE_PROPERTY(float, centre_x) = 0.0f;
    ACKEE_PROPERTY(float, centre_z) = -0.8f;
    // How far from it the camera stays, and how high, in metres.
    ACKEE_PROPERTY(float, radius) = 4.6f;
    ACKEE_PROPERTY(float, height) = 1.75f;
    // How high above the centre it looks.
    ACKEE_PROPERTY(float, target_height) = 1.2f;
    // How far either side of straight on the sweep goes, in degrees.
    ACKEE_PROPERTY(float, sweep_degrees) = 30.0f;
    // How long one sweep there and back takes, in seconds.
    ACKEE_PROPERTY(float, period) = 24.0f;

    void on_tick(float) override {
        // Rust's TAU is two pi exactly, since doubling a float is exact, and its
        // `to_radians` multiplies by pi over 180 worked out as a float.
        constexpr float tau = 2.0f * std::numbers::pi_v<float>;
        constexpr float radians_per_degree = std::numbers::pi_v<float> / 180.0f;
        const float elapsed_seconds = static_cast<float>(elapsed());
        const float phase = tau * elapsed_seconds / std::max(period.get(), 0.01f);
        const float degrees = sweep_degrees.get() * std::sin(phase);
        const float angle = degrees * radians_per_degree;
        ackee::Transform camera = get_transform();
        camera.translation = ackee::Vec3{
            centre_x.get() + radius.get() * std::sin(angle),
            height.get(),
            centre_z.get() + radius.get() * std::cos(angle),
        };
        const ackee::Vec3 target{centre_x.get(), target_height.get(), centre_z.get()};
        set_transform(camera.looking_at(target, ackee::Vec3::up()));
        set_global("orbit", static_cast<double>(degrees));
    }
};
ACKEE_REGISTER(Orbit);
