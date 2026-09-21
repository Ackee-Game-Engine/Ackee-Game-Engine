// Swings the camera through an arc in front of Ada and follows her up the lawn. Same behaviour
// as PortraitCamera in samples/portrait_rust/src/lib.rs.
#include "portrait.hpp"

class PortraitCamera : public ackee::Component {
    ACKEE_COMPONENT(PortraitCamera)
public:
    ACKEE_PROPERTY(float, radius) = portrait::radius;
    ACKEE_PROPERTY(float, height) = portrait::height;
    ACKEE_PROPERTY(float, target_height) = portrait::target_height;
    /// Degrees either side of straight in front, and the seconds one swing takes.
    ACKEE_PROPERTY(float, sweep) = portrait::sweep;
    ACKEE_PROPERTY(float, sweep_seconds) = portrait::sweep_seconds;
    /// Where the arc starts, in degrees; 0 is straight in front of her.
    ACKEE_PROPERTY(float, start_degrees) = 8.0f;
    /// Where the lens is now, in degrees, for the report.
    ACKEE_PROPERTY(float, orbit) = 0.0f;

    void on_tick(float /*dt*/) override {
        const float elapsed = static_cast<float>(this->elapsed());
        const float phase = elapsed / std::max(sweep_seconds.get(), 0.01f) * portrait::tau;
        orbit = start_degrees + sweep * std::sin(phase);

        ackee::Vec3 stage{};
        if (const auto ada = find_entity(portrait::ada)) {
            if (const auto transform = get_transform(*ada)) {
                stage = transform->translation;
            }
        }
        const float angle = orbit * portrait::degrees_to_radians;
        // Straight in front of her is -Z, which is the way a character faces.
        ackee::Transform camera = get_transform();
        camera.translation = ackee::Vec3{
            stage.x + std::sin(angle) * radius,
            stage.y + height,
            stage.z - std::cos(angle) * radius,
        };
        const ackee::Vec3 target{stage.x, stage.y + target_height, stage.z};
        set_transform(camera.looking_at(target, ackee::Vec3::up()));
        set_global("orbit", static_cast<double>(orbit.get()));
    }
};
ACKEE_REGISTER(PortraitCamera);
