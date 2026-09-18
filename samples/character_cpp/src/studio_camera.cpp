// Circles the camera around the character and frames either the whole figure or a
// head-and-shoulders portrait. Same behaviour as StudioCamera in
// samples/character_rust/src/lib.rs.
#include "studio.hpp"

#include <algorithm>

class StudioCamera : public ackee::Component {
    ACKEE_COMPONENT(StudioCamera)
public:
    ACKEE_PROPERTY(float, radius) = studio::full[0];
    ACKEE_PROPERTY(float, height) = studio::full[1];
    ACKEE_PROPERTY(float, target_height) = studio::full[2];
    ACKEE_PROPERTY(float, degrees_per_second) = 9.0f;
    ACKEE_PROPERTY(float, start_degrees) = 20.0f;
    /// Degrees around the character, 0 straight in front of it.
    ACKEE_PROPERTY(float, orbit) = 0.0f;
    /// How far the dolly has been pushed or pulled, in metres.
    ACKEE_PROPERTY(float, dolly) = 0.0f;
    /// 0 for the whole figure, 1 for the portrait, easing between the two.
    ACKEE_PROPERTY(float, portrait) = 0.0f;
    ACKEE_PROPERTY(bool, close_up) = false;
    ACKEE_PROPERTY(bool, started) = false;

    void on_tick(float dt) override {
        if (!started) {
            orbit = start_degrees.get();
            started = true;
        }
        orbit = studio::wrap_turn(orbit + (degrees_per_second + axis("Orbit") * 70.0f) * dt);
        dolly = std::clamp(dolly - axis("Dolly") * 1.4f * dt, -1.4f, 3.0f);
        if (action_pressed("Portrait")) {
            close_up = !close_up.get();
        }
        // Ease between the two framings rather than cutting between them.
        const float wanted = close_up ? 1.0f : 0.0f;
        portrait = portrait + std::clamp(wanted - portrait, -2.5f * dt, 2.5f * dt);
        const float eased = portrait * portrait * (3.0f - 2.0f * portrait);

        ackee::Vec3 stage{};
        if (const auto character = find_entity("Character")) {
            if (const auto transform = get_transform(*character)) {
                stage = transform->translation;
            }
        }
        const auto blend = [eased](float whole, float close) { return whole + (close - whole) * eased; };
        const float distance =
            std::max(blend(radius, studio::portrait[0]) + dolly * blend(1.0f, 0.25f), 0.45f);
        const ackee::Vec3 target{stage.x, blend(target_height, studio::portrait[2]), stage.z};

        const float angle = orbit * studio::degrees_to_radians;
        ackee::Transform camera = get_transform();
        camera.translation = ackee::Vec3{
            stage.x + std::sin(angle) * distance,
            blend(height, studio::portrait[1]),
            stage.z - std::cos(angle) * distance,
        };
        set_transform(camera.looking_at(target, ackee::Vec3::up()));
    }
};
ACKEE_REGISTER(StudioCamera);
