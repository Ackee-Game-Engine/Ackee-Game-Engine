// Turns the pedestal fan and blows the wind it stands for. Same behaviour as FanSpin in
// samples/portrait_rust/src/lib.rs.
#include "portrait.hpp"

class FanSpin : public ackee::Component {
    ACKEE_COMPONENT(FanSpin)
public:
    ACKEE_PROPERTY(float, turns_per_second) = 1.35f;
    /// Which way it blows, in degrees about Y from +Z. The fan stands in the corner facing
    /// along Z, and this is the few degrees off it that put the draught across her.
    ACKEE_PROPERTY(float, facing_degrees) = portrait::fan_facing;
    /// How hard it blows, in metres a second.
    ACKEE_PROPERTY(float, speed) = portrait::fan_speed;
    /// Seconds the wind takes to rise or fall when the fan is switched.
    ACKEE_PROPERTY(float, ease_seconds) = portrait::fan_ease_seconds;
    ACKEE_PROPERTY(bool, running) = true;
    /// How much of `speed` is blowing now, 0 to 1.
    ACKEE_PROPERTY(float, at) = 1.0f;

    void on_tick(float dt) override {
        if (action_pressed("Fan")) {
            running = !running.get();
            set_status(running ? "Fan on" : "Fan off");
        }
        const float wanted = running ? 1.0f : 0.0f;
        const float step = dt / std::max(ease_seconds.get(), 0.01f);
        at = std::clamp(at + std::clamp(wanted - at.get(), -step, step), 0.0f, 1.0f);

        // The blades turn about Z, which is the way the fan faces.
        const float turns = static_cast<float>(elapsed()) * turns_per_second.get();
        ackee::Transform fan = get_transform();
        fan.rotation = ackee::Quat::from_rotation_z(turns * portrait::tau);
        set_transform(fan);

        const float angle = facing_degrees * portrait::degrees_to_radians;
        const float blowing = speed * portrait::eased(at);
        set_wind(ackee::Vec3{std::sin(angle) * blowing, 0.0f, std::cos(angle) * blowing});
        float whole = 0.0f;
        set_global("fan", static_cast<double>(std::modf(turns, &whole)));
        set_global("wind", static_cast<double>(blowing));
    }
};
ACKEE_REGISTER(FanSpin);
